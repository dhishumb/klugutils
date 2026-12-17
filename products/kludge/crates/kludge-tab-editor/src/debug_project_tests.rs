//! `kludge debug --project` (8.19): the Editor starts a fake `issei` (a
//! `/bin/sh` script that writes a scripted events file, then waits - at
//! most 30 s - for more lines or a SIGTERM, which it counts and answers
//! with `stopping` + `down`) and attaches to the in-process `DapFake`s
//! the events name. A child of `roots_tests` for its fakes. The tests
//! wait on what the editor shows or the script recorded, never on the
//! clock (60 s is a hang catcher). Nothing touches the user's Issei, the
//! kludge server or the Keychain: the script, its events file and its
//! records live under the test's temp dir.
use super::*;
use crate::debug_launch::DebugProjectOpen;
use crate::debug_project::{BottomTab, Column, Source};
use std::os::unix::fs::PermissionsExt;

/// The fake `issei`: `--version`, `list --json` (`list.json`), `profile
/// list --json` (`[]`) and `launch ... --events <file>`: `events.jsonl`
/// appended to the events file, then each `more` file as it appears; on
/// SIGTERM a line in `terms`, `stopping`, `down`, exit 0. Its argv goes
/// to `argv`, the variables the env tests look at to `env`.
const FAKE_ISSEI: &str = r#"#!/bin/sh
D="$(dirname "$0")"
case "$1" in
  --version) echo "issei 7.3.0"; exit 0 ;;
  list) cat "$D/list.json"; exit 0 ;;
  profile) echo '[]'; exit 0 ;;
esac
echo "$*" > "$D/argv"
{
  echo "PATH=$PATH"
  echo "UV_PROJECT_ENVIRONMENT=${UV_PROJECT_ENVIRONMENT-<unset>}"
  echo "PROFILE_X=${PROFILE_X-<unset>}"
} > "$D/env"
ev=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--events" ]; then ev="$2"; fi
  shift
done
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
while [ $i -lt 600 ]; do
  if [ -f "$D/more" ]; then cat "$D/more" >> "$ev"; rm -f "$D/more"; fi
  if [ -f "$D/quit" ]; then exit "$(cat "$D/quit")"; fi
  sleep 0.05 &
  sl=$!
  wait $sl
  sl=""
  i=$((i + 1))
done
"#;

/// A fake issei in `dir/issei/` with `events` as its first lines.
fn fake_issei(dir: &Path, events: &[serde_json::Value]) -> PathBuf {
    let d = dir.join("issei");
    fs::create_dir_all(&d).unwrap();
    let script = d.join("issei");
    fs::write(&script, FAKE_ISSEI).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(d.join("events.jsonl"), lines(events)).unwrap();
    script
}

fn lines(events: &[serde_json::Value]) -> String {
    events.iter().map(|e| format!("{e}\n")).collect()
}

/// More events for the running fake (after it took the last batch).
fn more(fx: &mut Fx, events: &[serde_json::Value]) {
    let d = fx.dir.join("issei");
    wait(&mut fx.tab, "the fake took the last batch", |_| {
        !d.join("more").exists()
    });
    let tmp = d.join("more.tmp");
    fs::write(&tmp, lines(events)).unwrap();
    fs::rename(&tmp, d.join("more")).unwrap();
}

/// The SIGTERMs the fake got.
fn terms(dir: &Path) -> usize {
    fs::read_to_string(dir.join("issei").join("terms"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}

fn planned(apps: &[(&str, bool)]) -> serde_json::Value {
    serde_json::json!({"type": "planned", "apps": apps.iter().map(|(a, debug)| serde_json::json!({
        "app": a, "kind": "python", "role": "service", "port": null, "debug_port": null,
        "argv": [], "venv": null, "mode": if *debug { "debug" } else { "run" },
        "adapter": if *debug { "debugpy" } else { "none" },
    })).collect::<Vec<_>>()})
}

fn out(app: &str, line: &str) -> serde_json::Value {
    serde_json::json!({"type": "output", "app": app, "stream": "stdout", "line": line})
}

fn err(app: &str, line: &str) -> serde_json::Value {
    serde_json::json!({"type": "output", "app": app, "stream": "stderr", "line": line})
}

fn ready(dir: &Path, app: &str, port: u16) -> serde_json::Value {
    serde_json::json!({"type": "debug_ready", "app": app, "adapter": "debugpy", "port": port,
        "pid": 1, "root": dir.display().to_string(),
        "cwd": dir.join(app).display().to_string(), "launch_json": null, "config": "x"})
}

/// Debug the project `acme` with the fake issei; the events file under
/// the test's dir.
fn open_project(fx: &mut Fx, script: &Path) {
    fx.tab.project_events_base = Some(fx.dir.join("run"));
    let open = DebugProjectOpen {
        project: Some("acme".into()),
        issei: Some(script.display().to_string()),
        ..Default::default()
    };
    let target = format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_PROJECT,
        serde_json::to_string(&open).unwrap()
    );
    fx.tab.open_target(&target);
    assert!(fx.tab.project.is_some(), "{}", status(&fx.tab));
}

fn output(tab: &EditorTab) -> String {
    tab.project.as_ref().unwrap().output_text()
}

fn project_header(tab: &EditorTab) -> String {
    let p = tab.project.as_ref().unwrap();
    tab.project_header(p, 400)
        .iter()
        .map(|s| s.content.to_string())
        .collect()
}

/// The screen at `w`x`h`, one string per row.
fn screen(tab: &mut EditorTab, w: u16, h: u16) -> Vec<String> {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    let buf = term
        .draw(|f| tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

/// Stop the fake (one SIGTERM) and wait for its `down`, so no script
/// outlives the test.
fn stop_and_wait(fx: &mut Fx) {
    // The script traps TERM once it has written its first events.
    wait(&mut fx.tab, "the fake running", |t| {
        t.project
            .as_ref()
            .is_some_and(|p| !p.apps.is_empty() || p.down)
    });
    if fx.tab.project.as_ref().is_some_and(|p| !p.down) {
        fx.tab.debug_project_stop();
        wait(&mut fx.tab, "down", |t| {
            t.project.as_ref().is_some_and(|p| p.down)
        });
    }
}

/// The program's lines from before its debugger listens are in Output;
/// the attach then has no `redirectOutput` (Issei's events carry the
/// output), and the debugger's own `output` events stay out of the
/// console.
#[test]
fn output_before_debug_ready_shows_and_the_attach_asks_for_none() {
    let mut fx = fixture("proj-early");
    let dir = fx.dir.clone();
    let api = DapFake::start();
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true)]),
            out("api", "INFO configured logging at import"),
            err("api", "WARN no cache"),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the early lines", |t| {
        output(t).contains("INFO configured logging at import")
            && output(t).contains("WARN no cache")
    });
    assert!(fx.tab.debug_set.is_none(), "no debugger yet");
    let argv = fs::read_to_string(dir.join("issei/argv")).unwrap();
    assert!(
        argv.starts_with("launch acme --mode debug --force --events "),
        "{argv}"
    );

    more(&mut fx, &[ready(&dir, "api", api.port)]);
    wait(&mut fx.tab, "api attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps[0].link == Link::Attached)
    });
    let args = api.last_attach().expect("an attach");
    assert!(args.get("redirectOutput").is_none(), "{args}");
    assert_eq!(args["connect"]["port"], api.port, "{args}");
    assert!(
        project_header(&fx.tab).contains("1 api [attached]"),
        "{}",
        project_header(&fx.tab)
    );

    // debugpy's own copy (js-debug sends console.log on its own) is not
    // shown twice: the console keeps the debugger's messages only.
    api.output("stdout", "doubled line\n");
    more(&mut fx, &[out("api", "after attach")]);
    wait(&mut fx.tab, "the later line", |t| {
        output(t).contains("after attach")
    });
    wait(&mut fx.tab, "the attach note", |t| {
        t.dap_console.doc.text.contains("attached: api")
    });
    for _ in 0..20 {
        fx.tab.poll();
    }
    assert!(
        !fx.tab.dap_console.doc.text.contains("doubled line"),
        "{}",
        fx.tab.dap_console.doc.text
    );
    stop_and_wait(&mut fx);
}

/// An app that dies at start: `[failed]` in the header, its lines in
/// Output (which turns to it), the reason on the status line.
#[test]
fn a_failing_app_shows_failed_and_its_lines() {
    let mut fx = fixture("proj-fail");
    let dir = fx.dir.clone();
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true), ("worker", false)]),
            out("api", "api starting"),
            err("worker", "Traceback (most recent call last):"),
            err("worker", "ImportError: no module named redis"),
            serde_json::json!({"type": "exited", "app": "worker", "code": 1, "signal": null}),
            serde_json::json!({"type": "fail", "app": "worker", "reason": "exited with code 1",
                "tail": ["ImportError: no module named redis"]}),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "worker failed", |t| {
        project_header(t).contains("2 worker [failed]")
    });
    wait(&mut fx.tab, "worker's lines", |t| {
        output(t).contains("ImportError: no module named redis")
    });
    let p = fx.tab.project.as_ref().unwrap();
    assert_eq!(p.source, Source::App("worker".into()));
    assert_eq!(p.tab, BottomTab::Output);
    assert!(
        !output(&fx.tab).contains("api starting"),
        "{}",
        output(&fx.tab)
    );
    assert!(
        status(&fx.tab).contains("worker failed: exited with code 1"),
        "{}",
        status(&fx.tab)
    );
    let rows = screen(&mut fx.tab, 120, 40);
    assert!(
        rows.iter().any(|r| r.contains("2 worker [failed]")),
        "{rows:#?}"
    );
    assert!(
        rows.iter()
            .any(|r| r.contains("ImportError: no module named redis")),
        "{rows:#?}"
    );
    stop_and_wait(&mut fx);
}

/// Issei's own order when a service fails (seen live with Issei 7.3):
/// `fail`, `teardown` naming it, the other apps' exits by SIGTERM,
/// `down`. The status still names the failed app after `down`, the
/// others read `stopped` (not `exited`), and their debugger lets go -
/// `ended`, never retried on a port nothing holds.
#[test]
fn a_failed_service_teardown_keeps_its_status_through_down() {
    let mut fx = fixture("proj-teardown");
    let dir = fx.dir.clone();
    let api = DapFake::start();
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true), ("worker", false)]),
            ready(&dir, "api", api.port),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps[0].link == Link::Attached)
    });
    more(
        &mut fx,
        &[
            err("worker", "ModuleNotFoundError: No module named 'redis'"),
            serde_json::json!({"type": "exited", "app": "worker", "code": 1, "signal": null}),
            serde_json::json!({"type": "fail", "app": "worker", "reason": "service exited (code 1)",
                "tail": ["ModuleNotFoundError: No module named 'redis'"]}),
            serde_json::json!({"culprits": ["worker"], "reason": "service exited", "type": "teardown"}),
            serde_json::json!({"type": "exited", "app": "api", "code": null, "signal": 15}),
            serde_json::json!({"errors": [], "restored": 2, "type": "down"}),
        ],
    );
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    let st = status(&fx.tab);
    assert!(
        st.contains("worker failed - every app stopped, .env files restored"),
        "{st}"
    );
    let header = project_header(&fx.tab);
    assert!(header.contains("1 api [stopped]"), "{header}");
    assert!(header.contains("2 worker [failed]"), "{header}");
    assert!(
        matches!(
            fx.tab.debug_set.as_ref().unwrap().apps[0].link,
            Link::Ended(_)
        ),
        "{:?}",
        fx.tab.debug_set.as_ref().unwrap().apps[0].link
    );
    let issei = fx.tab.project.as_ref().unwrap().issei_text();
    assert!(
        issei.contains("teardown: service exited (worker)"),
        "{issei}"
    );
    // The fake ends (and is reaped) before the test's dir goes.
    fs::write(dir.join("issei/quit"), "1").unwrap();
    wait(&mut fx.tab, "the fake reaped", |t| {
        t.project
            .as_ref()
            .is_some_and(|p| lock_log_of(p).exited.is_some())
    });
    assert_eq!(terms(&dir), 0);
}

/// `s` on the bottom panel: the front app, each app, then every app with
/// each line tagged.
#[test]
fn all_apps_tags_each_line() {
    let mut fx = fixture("proj-all");
    let dir = fx.dir.clone();
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true), ("web", false)]),
            out("api", "a1"),
            out("web", "w1"),
            out("api", "a2"),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "api's lines", |t| output(t).contains("a2"));
    assert!(
        !output(&fx.tab).contains("w1"),
        "the front app's only: {}",
        output(&fx.tab)
    );
    feed(&mut fx.tab, " dt");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    feed(&mut fx.tab, "s");
    assert_eq!(
        fx.tab.project.as_ref().unwrap().source,
        Source::App("api".into())
    );
    feed(&mut fx.tab, "s");
    assert_eq!(output(&fx.tab), "w1");
    feed(&mut fx.tab, "s");
    assert_eq!(fx.tab.project.as_ref().unwrap().source, Source::All);
    assert_eq!(output(&fx.tab), "[api] a1\n[web] w1\n[api] a2");
    more(&mut fx, &[out("web", "w2")]);
    wait(&mut fx.tab, "a tagged new line", |t| {
        output(t).ends_with("[web] w2")
    });
    let rows = screen(&mut fx.tab, 120, 40);
    assert!(rows.iter().any(|r| r.contains("all apps v")), "{rows:#?}");
    feed(&mut fx.tab, "s");
    assert_eq!(fx.tab.project.as_ref().unwrap().source, Source::Front);
    stop_and_wait(&mut fx);
}

/// `<leader> w 2` brings web's debugger to the front: Output shows web's
/// lines and the console is web's.
#[test]
fn switching_the_front_app_switches_output_and_the_console() {
    let mut fx = fixture("proj-front");
    let dir = fx.dir.clone();
    let (api, web) = (DapFake::start(), DapFake::start());
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true), ("web", true)]),
            out("api", "api line"),
            out("web", "web line"),
            ready(&dir, "api", api.port),
            ready(&dir, "web", web.port),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "both attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps.len() == 2 && s.apps.iter().all(|a| a.link == Link::Attached))
    });
    for f in [&api, &web] {
        wait(&mut fx.tab, "configured", |_| {
            f.count("configurationDone") == 1
        });
    }
    wait(&mut fx.tab, "api's output", |t| {
        output(t).contains("api line")
    });
    assert!(!output(&fx.tab).contains("web line"), "{}", output(&fx.tab));
    wait(&mut fx.tab, "api's console", |t| {
        t.dap_console.doc.text.contains("attached: api")
    });

    feed(&mut fx.tab, " w2");
    assert_eq!(front(&fx.tab), 1);
    wait(&mut fx.tab, "web's output", |t| {
        output(t).contains("web line")
    });
    assert!(!output(&fx.tab).contains("api line"), "{}", output(&fx.tab));
    wait(&mut fx.tab, "web's console", |t| {
        t.dap_console.doc.text.contains("attached: web")
    });
    assert!(
        !fx.tab.dap_console.doc.text.contains("attached: api"),
        "{}",
        fx.tab.dap_console.doc.text
    );
    let h = project_header(&fx.tab);
    assert!(
        h.contains("1 api [attached]") && h.contains("2 web [attached]"),
        "{h}"
    );
    stop_and_wait(&mut fx);
}

/// Output follows the tail; `k` stops following (new lines leave the
/// cursor), `G` follows again.
#[test]
fn follow_pauses_on_scroll_and_resumes_at_the_end() {
    let mut fx = fixture("proj-follow");
    let dir = fx.dir.clone();
    let mut evs = vec![planned(&[("api", true)])];
    evs.extend((0..30).map(|i| out("api", &format!("line {i}"))));
    let script = fake_issei(&dir, &evs);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "30 lines", |t| output(t).contains("line 29"));
    let cursor = |t: &EditorTab| t.project.as_ref().unwrap().output.view.cursor;
    let last = |t: &EditorTab| t.project.as_ref().unwrap().output.doc.lines() - 1;
    assert_eq!(cursor(&fx.tab), last(&fx.tab), "following");
    feed(&mut fx.tab, " dt");
    feed(&mut fx.tab, "kk");
    assert!(!fx.tab.project.as_ref().unwrap().output_follow);
    let at = cursor(&fx.tab);
    more(&mut fx, &[out("api", "line 30"), out("api", "line 31")]);
    wait(&mut fx.tab, "two more", |t| output(t).contains("line 31"));
    assert_eq!(cursor(&fx.tab), at, "paused");
    feed(&mut fx.tab, "G");
    assert!(fx.tab.project.as_ref().unwrap().output_follow);
    more(&mut fx, &[out("api", "line 32")]);
    wait(&mut fx.tab, "one more", |t| output(t).contains("line 32"));
    assert_eq!(cursor(&fx.tab), last(&fx.tab), "following again");
    stop_and_wait(&mut fx);
}

/// `<leader> d q`: exactly one SIGTERM (a second press sends none), the
/// status waits for `down`; the events file is 0600 while Issei runs and
/// gone after it exits; the tab going away sends nothing more.
#[test]
fn quit_sends_one_sigterm_waits_for_down_and_removes_the_events_file() {
    let mut fx = fixture("proj-quit");
    let dir = fx.dir.clone();
    let script = fake_issei(&dir, &[planned(&[("api", true)]), out("api", "up")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("up"));
    let events = fx
        .tab
        .project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .events
        .clone();
    assert!(
        events.starts_with(dir.join("run").join("debug")),
        "{}",
        events.display()
    );
    let mode = fs::metadata(&events).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "{:o}", mode);
    let folder = fs::metadata(events.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(folder, 0o700, "{:o}", folder);

    feed(&mut fx.tab, " dq");
    assert!(
        status(&fx.tab).contains("stopping the apps"),
        "{}",
        status(&fx.tab)
    );
    feed(&mut fx.tab, " dq");
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    assert!(
        status(&fx.tab).contains("apps stopped"),
        "{}",
        status(&fx.tab)
    );
    assert!(
        project_header(&fx.tab).contains("[stopped]"),
        "{}",
        project_header(&fx.tab)
    );
    wait(&mut fx.tab, "the events file removed", |_| !events.exists());
    assert_eq!(terms(&dir), 1);
    fx.tab.project = None;
    assert_eq!(terms(&dir), 1, "dropping the view after down sends none");
}

/// `<leader> d l` leaves the apps running (no signal; the server's board
/// keeps the launch), and opening the project again takes it back,
/// replaying its output and attaching again.
#[test]
fn detach_sends_none_and_a_new_open_takes_the_launch_back() {
    let mut fx = fixture("proj-detach");
    let dir = fx.dir.clone();
    let api = DapFake::start();
    let board = Arc::new(debug_set::DebugSetBoard::default());
    fx.tab.set_debug_board(board.clone());
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true)]),
            out("api", "kept line"),
            ready(&dir, "api", api.port),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps[0].link == Link::Attached)
    });
    let events = fx
        .tab
        .project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .events
        .clone();

    feed(&mut fx.tab, " dl");
    assert!(fx.tab.project.is_none());
    assert!(fx.tab.debug_set.is_none());
    assert!(board.holds_launch("project:acme@"));
    assert!(
        status(&fx.tab).contains("keep running"),
        "{}",
        status(&fx.tab)
    );
    // The script still runs and still gets events.
    more(&mut fx, &[out("api", "while away")]);
    assert_eq!(terms(&dir), 0, "detach signals nothing");
    assert!(events.exists());

    open_project(&mut fx, &script);
    assert!(status(&fx.tab).contains("took back"), "{}", status(&fx.tab));
    assert!(!board.holds_launch("project:acme@"));
    wait(&mut fx.tab, "the replayed output", |t| {
        output(t).contains("kept line") && output(t).contains("while away")
    });
    wait(&mut fx.tab, "attached again", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps[0].link == Link::Attached)
    });
    stop_and_wait(&mut fx);
    assert_eq!(terms(&dir), 1);
}

/// With no server (standalone), there is nowhere to keep the launch: the
/// detach is refused and the apps keep their owner.
#[test]
fn detach_without_a_server_is_refused() {
    let mut fx = fixture("proj-detach-none");
    let dir = fx.dir.clone();
    let script = fake_issei(&dir, &[planned(&[("api", true)])]);
    open_project(&mut fx, &script);
    feed(&mut fx.tab, " dl");
    assert!(fx.tab.project.is_some());
    assert!(
        status(&fx.tab).contains("needs the kludge server"),
        "{}",
        status(&fx.tab)
    );
    stop_and_wait(&mut fx);
}

/// Open `open` (its `issei` set to the fake) with the events file under
/// the test's dir.
fn open_with(fx: &mut Fx, script: &Path, mut open: DebugProjectOpen) {
    fx.tab.project_events_base = Some(fx.dir.join("run"));
    open.issei = Some(script.display().to_string());
    let target = format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_PROJECT,
        serde_json::to_string(&open).unwrap()
    );
    fx.tab.open_target(&target);
    assert!(fx.tab.project.is_some(), "{}", status(&fx.tab));
}

/// The running launch's handle (the server's view of it).
fn handle_of(tab: &EditorTab) -> crate::debug_launch::LaunchHandle {
    tab.project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .handle()
}

fn target(profile: bool, name: &str) -> debug_set::LaunchTarget {
    debug_set::LaunchTarget {
        profile,
        name: name.into(),
        env: None,
    }
}

const STOP_APPEARS: Duration = Duration::from_secs(5);
const STOP_DOWN: Duration = Duration::from_secs(60);

/// 8.19.1, gap 1: the last client going away (a pane closed, the client
/// killed) stops the apps - one SIGTERM - and the detached session sees
/// `down`; a second detach, or the session's end, sends nothing more. A
/// detach alone (a switch to another session) stops nothing.
#[test]
fn the_last_client_going_sends_one_sigterm_and_down_lands() {
    let mut fx = fixture("proj-gone");
    let dir = fx.dir.clone();
    fx.tab
        .set_debug_board(Arc::new(debug_set::DebugSetBoard::default()));
    let script = fake_issei(&dir, &[planned(&[("api", true)]), out("api", "up")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("up"));
    let h = handle_of(&fx.tab);

    // A switch away: detached, the apps run on; the client comes back.
    fx.tab.client_detached();
    assert_eq!(h.terms(), 0, "a switch away signals nothing");
    assert!(h.is_live());
    fx.tab.client_attached();

    fx.tab.client_detached();
    fx.tab.client_gone();
    assert_eq!(h.terms(), 1, "one SIGTERM at once");
    assert!(
        status(&fx.tab).contains("its client went away - stopping the apps"),
        "{}",
        status(&fx.tab)
    );
    // Detached, the session still polls: `down` lands.
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    assert!(
        project_header(&fx.tab).contains("[stopped]"),
        "{}",
        project_header(&fx.tab)
    );
    fx.tab.client_attached();
    fx.tab.client_detached();
    fx.tab.client_gone();
    fx.tab.session_ending();
    assert_eq!(h.terms(), 1);
    assert_eq!(terms(&dir), 1, "the fake got exactly one");
}

/// `<leader> d l` is the one way to leave the apps running: the client
/// going after it sends nothing; the launch is still reachable from
/// outside (`--stop`), which stops it on the board.
#[test]
fn an_explicit_detach_then_the_client_going_sends_none() {
    let mut fx = fixture("proj-gone-detach");
    let dir = fx.dir.clone();
    let board = Arc::new(debug_set::DebugSetBoard::default());
    fx.tab.set_debug_board(board.clone());
    let script = fake_issei(&dir, &[planned(&[("api", true)]), out("api", "up")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("up"));
    let h = handle_of(&fx.tab);

    feed(&mut fx.tab, " dl");
    assert!(fx.tab.project.is_none());
    fx.tab.client_detached();
    fx.tab.client_gone();
    fx.tab.session_ending();
    assert_eq!(h.terms(), 0, "a detach and a client gone signal nothing");
    assert!(h.is_live());
    assert!(board.holds_launch("project:acme@"));

    assert_eq!(
        board.stop_launches(&target(false, "acme"), STOP_APPEARS, STOP_DOWN),
        Ok(1)
    );
    assert!(h.is_down());
    assert_eq!(h.terms(), 1);
    assert!(
        !board.holds_launch("project:acme@"),
        "the ended launch left the board"
    );
    wait(&mut fx.tab, "the fake reaped", |_| h.exited().is_some());
    assert_eq!(terms(&dir), 1);
}

/// 8.19.1, gap 2: a launch is on the server's list from its start, so it
/// stops from outside before any `debug_ready` - and the session showing
/// it sees `down` as after `<leader> d q`. Nothing left: `Err`.
#[test]
fn stop_from_outside_before_debug_ready() {
    let mut fx = fixture("proj-stop-early");
    let dir = fx.dir.clone();
    let board = Arc::new(debug_set::DebugSetBoard::default());
    fx.tab.set_debug_board(board.clone());
    let script = fake_issei(&dir, &[planned(&[("api", true)]), out("api", "booting")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("booting"));
    assert!(fx.tab.debug_set.is_none(), "no debugger yet");

    assert_eq!(
        board.stop_launches(&target(false, "acme"), STOP_APPEARS, STOP_DOWN),
        Ok(1)
    );
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    assert!(
        status(&fx.tab).contains("apps stopped"),
        "{}",
        status(&fx.tab)
    );
    assert_eq!(terms(&dir), 1);
    assert_eq!(
        board.stop_launches(&target(false, "acme"), Duration::ZERO, STOP_DOWN),
        Err("nothing is running for project acme".into())
    );
}

/// A launch with no debuggable app (every app `run`) never opens a debug
/// set; `--stop` reaches it all the same.
#[test]
fn stop_from_outside_with_no_debuggable_app() {
    let mut fx = fixture("proj-stop-nodebug");
    let dir = fx.dir.clone();
    let board = Arc::new(debug_set::DebugSetBoard::default());
    fx.tab.set_debug_board(board.clone());
    let script = fake_issei(&dir, &[planned(&[("web", false)]), out("web", "serving")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("serving"));
    assert_eq!(
        board.stop_launches(&target(false, "acme"), STOP_APPEARS, STOP_DOWN),
        Ok(1)
    );
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    assert!(fx.tab.debug_set.is_none());
    assert_eq!(terms(&dir), 1);
}

/// A project and a profile of one name: two keys, two debug sets
/// (`acme`, `profile-acme`), and `--stop` of one leaves the other
/// running. The server's end stops what is left.
#[test]
fn a_project_and_a_profile_of_one_name_are_kept_apart() {
    let board = Arc::new(debug_set::DebugSetBoard::default());
    let mut a = fixture("proj-clash-a");
    let mut b = fixture("proj-clash-b");
    a.tab.set_debug_board(board.clone());
    b.tab.set_debug_board(board.clone());
    let sa = fake_issei(&a.dir, &[planned(&[("api", true)]), out("api", "a up")]);
    let sb = fake_issei(&b.dir, &[planned(&[("api", true)]), out("api", "b up")]);
    open_with(
        &mut a,
        &sa,
        DebugProjectOpen {
            project: Some("acme".into()),
            ..Default::default()
        },
    );
    open_with(
        &mut b,
        &sb,
        DebugProjectOpen {
            profile: Some("acme".into()),
            ..Default::default()
        },
    );
    wait(&mut a.tab, "a's line", |t| output(t).contains("a up"));
    wait(&mut b.tab, "b's line", |t| output(t).contains("b up"));
    let (pa, pb) = (
        a.tab.project.as_ref().unwrap(),
        b.tab.project.as_ref().unwrap(),
    );
    assert_eq!(
        (pa.key.as_str(), pb.key.as_str()),
        ("project:acme@", "profile:acme@")
    );
    assert_eq!(
        (pa.set_name.as_str(), pb.set_name.as_str()),
        ("acme", "profile-acme")
    );
    let (ha, hb) = (handle_of(&a.tab), handle_of(&b.tab));

    assert_eq!(
        board.stop_launches(&target(true, "acme"), STOP_APPEARS, STOP_DOWN),
        Ok(1)
    );
    assert!(hb.is_down());
    assert!(ha.is_live(), "the project of the same name runs on");
    assert_eq!(ha.terms(), 0);
    // An env that is not the launch's matches nothing.
    let other_env = debug_set::LaunchTarget {
        env: Some("dit".into()),
        ..target(false, "acme")
    };
    assert_eq!(
        board.stop_launches(&other_env, Duration::ZERO, STOP_DOWN),
        Err("nothing is running for project acme (env dit)".into())
    );
    assert_eq!(board.stop_every_launch(STOP_DOWN), (1, true));
    assert!(ha.is_down());
    wait(&mut a.tab, "a down", |t| t.project.as_ref().unwrap().down);
    wait(&mut b.tab, "b down", |t| t.project.as_ref().unwrap().down);
    assert_eq!((terms(&a.dir), terms(&b.dir)), (1, 1));
}

/// 8.19.1, gap 3: the client's variables reach Issei over the server's
/// environment; the session's profile `[env]` part still goes on top.
#[test]
fn the_client_env_reaches_issei_and_the_profile_goes_on_top() {
    let mut fx = fixture("proj-env");
    let dir = fx.dir.clone();
    let script = fake_issei(&dir, &[planned(&[("api", true)])]);
    let path = format!("{}:/usr/bin:/bin", dir.join("client-bin").display());
    fx.tab
        .ctx
        .set_child_env(vec![("PROFILE_X".into(), "from-profile".into())]);
    open_with(
        &mut fx,
        &script,
        DebugProjectOpen {
            project: Some("acme".into()),
            client_env: crate::debug_launch::ClientEnv(vec![
                ("PATH".into(), Some(path.clone())),
                (
                    "UV_PROJECT_ENVIRONMENT".into(),
                    Some("/venvs/from-client".into()),
                ),
            ]),
            ..Default::default()
        },
    );
    let env_file = dir.join("issei").join("env");
    wait(&mut fx.tab, "the fake's env", |_| {
        fs::read_to_string(&env_file).is_ok_and(|t| t.lines().count() == 3)
    });
    let env = fs::read_to_string(&env_file).unwrap();
    assert!(env.contains(&format!("PATH={path}\n")), "{env}");
    assert!(
        env.contains("UV_PROJECT_ENVIRONMENT=/venvs/from-client\n"),
        "{env}"
    );
    assert!(env.contains("PROFILE_X=from-profile\n"), "{env}");
    stop_and_wait(&mut fx);
}

/// The session's end (a quit, `--end`, `--close`, the server's end) stops
/// the apps and returns once `down` is read.
#[test]
fn the_sessions_end_stops_the_apps_and_waits_for_down() {
    let mut fx = fixture("proj-end");
    let dir = fx.dir.clone();
    let script = fake_issei(&dir, &[planned(&[("api", true)]), out("api", "up")]);
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the line", |t| output(t).contains("up"));
    let h = handle_of(&fx.tab);
    fx.tab.session_ending();
    assert!(h.is_down(), "session_ending returns after down");
    assert_eq!(h.terms(), 1);
    wait(&mut fx.tab, "the fake reaped", |_| h.exited().is_some());
    assert_eq!(terms(&dir), 1);
}

/// The layout at 200, 120 and 80 columns: the bottom panel spans the
/// whole width at a third of the body; the side column (8.20.0) is on
/// the left from the start at 100 columns and more with each pane's
/// empty state, hidden while everything runs at 80, shown at a stop;
/// `<leader> d k` flips it with the file tree; the header's hints are
/// never cut mid-word.
#[test]
fn the_layout_at_three_widths() {
    let mut fx = fixture("proj-layout");
    let dir = fx.dir.clone();
    let api = DapFake::start();
    let script = fake_issei(
        &dir,
        &[
            planned(&[("api", true)]),
            out("api", "hello"),
            ready(&dir, "api", api.port),
        ],
    );
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps[0].link == Link::Attached)
    });
    wait(&mut fx.tab, "configured", |_| {
        api.count("configurationDone") == 1
    });
    let file = dir.join("api").join("app.py");
    fx.tab.open_path(&file);
    let h = 40u16;
    let check_bottom = |rows: &[String], w: u16| {
        let top = rows
            .iter()
            .position(|r| r.contains("OUTPUT") && r.contains("DEBUG CONSOLE"))
            .unwrap_or_else(|| panic!("no bottom panel at {w}: {rows:#?}"));
        let row: Vec<char> = rows[top].chars().collect();
        assert_eq!(row.len(), w as usize);
        assert_eq!(
            row[0], '\u{250c}',
            "starts at column 0 at {w}: {}",
            rows[top]
        );
        assert_eq!(
            row[w as usize - 1],
            '\u{2510}',
            "ends at the last column at {w}: {}",
            rows[top]
        );
        // The panel runs from its top border to the row over the status.
        let height = (h as usize - 1) - top;
        assert_eq!(height, (h as usize - 2) / 3, "a third of the body at {w}");
        let bottom: Vec<char> = rows[h as usize - 2].chars().collect();
        assert_eq!(bottom[0], '\u{2514}');
        assert!(rows[0].contains("acme  1 api ["), "{}", rows[0]);
    };
    let side = |rows: &[String]| rows.iter().any(|r| r.contains("Breakpoints ("));
    // The column's box on the left: its top border at column 0.
    let side_left = |rows: &[String]| {
        rows.iter()
            .any(|r| r.starts_with('\u{250c}') && r.contains(" Breakpoints ("))
            || rows
                .iter()
                .any(|r| r.starts_with('\u{250c}') && r.contains(" Locals ("))
    };
    // 8.20.0: from the start, on the left, at 100 columns and more, with
    // each pane's empty state; at 80 hidden while everything runs.
    for w in [200u16, 120, 80] {
        fx.tab.dap_state = DapState::Running;
        let rows = screen(&mut fx.tab, w, h);
        check_bottom(&rows, w);
        if w >= 100 {
            assert!(side(&rows), "shown from the start at {w}: {rows:#?}");
            assert!(side_left(&rows), "on the left at {w}: {rows:#?}");
            let all = rows.join("\n");
            for want in [
                "shown when an app stops at a breakpoint",
                "no expressions - <leader> d a to add",
                "running",
                "1 api [attached]",
                "none - F9 on a line to set one",
            ] {
                assert!(all.contains(want), "{want:?} at {w}: {rows:#?}");
            }
        } else {
            assert!(!side(&rows), "hidden while running at {w}: {rows:#?}");
        }
        // The header's hints are whole words, never cut.
        let header = rows[0].trim_end();
        assert!(
            header.ends_with("continue")
                || header.ends_with("over")
                || header.ends_with("into")
                || header.ends_with("out")
                || header.ends_with("stop")
                || header.ends_with("files")
                || header.ends_with(']'),
            "header cut at {w}: {header:?}"
        );
    }
    api.stop(&file, 2);
    wait(&mut fx.tab, "stopped", |t| {
        matches!(t.dap_state, DapState::Stopped { .. })
    });
    for w in [200u16, 120, 80] {
        let rows = screen(&mut fx.tab, w, h);
        check_bottom(&rows, w);
        assert!(side(&rows), "shown at a stop at {w}: {rows:#?}");
        assert!(
            rows.iter()
                .any(|r| r.contains("Call Stack") || r.contains("Stack")),
            "{rows:#?}"
        );
    }
    // `<leader> d k` at 120 with the column up: the file tree instead,
    // at a stop too; again: the column back.
    screen(&mut fx.tab, 120, h);
    feed(&mut fx.tab, " dk");
    assert_eq!(fx.tab.project.as_ref().unwrap().column, Some(Column::Files));
    for w in [200u16, 120, 80] {
        let rows = screen(&mut fx.tab, w, h);
        check_bottom(&rows, w);
        assert!(!side(&rows), "the file tree at {w}: {rows:#?}");
    }
    feed(&mut fx.tab, " dk");
    assert_eq!(fx.tab.project.as_ref().unwrap().column, Some(Column::Debug));
    for w in [200u16, 120, 80] {
        fx.tab.dap_state = DapState::Running;
        let rows = screen(&mut fx.tab, w, h);
        check_bottom(&rows, w);
        assert!(side(&rows), "chosen stays at {w}: {rows:#?}");
    }
    // `f` zooms the bottom panel to the whole body.
    // (The set opened with no file, so the panel had the keys; Esc first.)
    fx.tab.dap_leave_panel();
    feed(&mut fx.tab, " dt");
    assert_eq!(
        fx.tab.dap_pane_focus,
        DapPaneFocus::Output,
        "{}",
        status(&fx.tab)
    );
    feed(&mut fx.tab, "f");
    assert!(fx.tab.dap_pane_max, "{}", status(&fx.tab));
    let rows = screen(&mut fx.tab, 120, h);
    assert!(rows[1].contains("OUTPUT"), "zoomed: {rows:#?}");
    stop_and_wait(&mut fx);
}

/// An empty `debug-project:` lists Issei's projects and apps; `Enter` on
/// an app debugs that app only (`--debug-apps`).
#[test]
fn the_picker_lists_issei_projects_and_starts_one() {
    let mut fx = fixture("proj-picker");
    let dir = fx.dir.clone();
    let script = fake_issei(&dir, &[planned(&[("api", true)])]);
    fs::write(
        dir.join("issei/list.json"),
        serde_json::json!([{"slug": "acme", "root": dir.display().to_string(),
            "apps": [{"id": "api", "enabled": true, "debug_kind": "debugpy"}]}])
        .to_string(),
    )
    .unwrap();
    fx.tab.project_events_base = Some(dir.join("run"));
    let open = DebugProjectOpen {
        issei: Some(script.display().to_string()),
        ..Default::default()
    };
    fx.tab.open_target(&format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_PROJECT,
        serde_json::to_string(&open).unwrap()
    ));
    wait(&mut fx.tab, "the picker", |t| t.picker.is_some());
    let labels: Vec<String> = fx
        .tab
        .picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|i| i.label.clone())
        .collect();
    assert_eq!(labels, ["acme  (every app, debugged)", "acme / api"]);
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Down,
        KeyModifiers::NONE,
    )));
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    assert!(fx.tab.project.is_some(), "{}", status(&fx.tab));
    wait(&mut fx.tab, "the launch", |_| {
        dir.join("issei/argv").exists()
    });
    let argv = fs::read_to_string(dir.join("issei/argv")).unwrap();
    assert!(
        argv.starts_with("launch acme --debug-apps api --force --events "),
        "{argv}"
    );
    stop_and_wait(&mut fx);
}

/// A launch Issei refuses before planning any app: the Issei tab comes
/// forward with its lines and the status says why.
#[test]
fn a_refused_launch_brings_the_issei_tab_forward() {
    let mut fx = fixture("proj-refused");
    let dir = fx.dir.clone();
    let script = fake_issei(
        &dir,
        &[
            serde_json::json!({"type": "preflight", "level": "error", "app": "api", "text": "no .venv"}),
            serde_json::json!({"type": "fail", "app": "acme", "reason": "pre-flight failed"}),
            serde_json::json!({"type": "down", "restored": [], "errors": []}),
        ],
    );
    fs::write(dir.join("issei/quit"), "1").unwrap();
    open_project(&mut fx, &script);
    wait(&mut fx.tab, "the Issei tab", |t| {
        t.project.as_ref().unwrap().tab == BottomTab::Issei
    });
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    let text = fx.tab.project.as_ref().unwrap().issei_text();
    assert!(text.contains("error: api: no .venv"), "{text}");
    assert!(
        text.contains("failed: pre-flight failed") || text.contains("acme: failed"),
        "{text}"
    );
    let rows = screen(&mut fx.tab, 120, 30);
    assert!(rows.iter().any(|r| r.contains("no .venv")), "{rows:#?}");
    assert_eq!(terms(&dir), 0);
}

/// A live run's world: a debug-built Issei, a python with debugpy, and
/// every directory either touches under the test's dir.
struct Live {
    issei: String,
    env: Vec<(String, String)>,
    proj: PathBuf,
}

const LIVE_ENV_FILE: &str = "LOG_LEVEL=DEBUG\nAPP_NAME=mine\n";

/// The work-shaped fixture (`acme/<app>/`: `pyproject.toml`, `server.py`,
/// `.env.example`, an `.env` of the user's, `.venv` - a link to
/// `KLUDGE_LIVE_PYTHON`'s venv, which has debugpy) added to a scratch
/// Issei, each app on its own `PORT`. `None` (and a line saying so)
/// without the two variables. Everything Issei reads or writes is under
/// `dir`: `HOME`, `ISSEI_HOME`, `KLUG_HOME`, the XDG dirs; its store is
/// keyed by `ISSEI_TEST_KEY` (a debug build never asks the Keychain for
/// a scratch home), the login shell is `/bin/sh` on that `HOME`, and the
/// Kludge / gh commands Issei may call do not exist.
fn live_setup(dir: &Path, apps: &[(&str, &str, u16)]) -> Option<Live> {
    let (Ok(python), Ok(issei)) = (
        std::env::var("KLUDGE_LIVE_PYTHON"),
        std::env::var("KLUDGE_LIVE_ISSEI"),
    ) else {
        eprintln!("skipped: KLUDGE_LIVE_PYTHON and KLUDGE_LIVE_ISSEI not set");
        return None;
    };
    let venv = Path::new(&python)
        .parent()
        .and_then(Path::parent)
        .expect("KLUDGE_LIVE_PYTHON is <venv>/bin/python")
        .to_path_buf();
    let home = dir.join("home");
    let run = dir.join("xdg-run");
    for d in [&home, &run] {
        fs::create_dir_all(d).unwrap();
    }
    fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
    let mut env: Vec<(String, String)> = vec![
        ("HOME".into(), home.display().to_string()),
        (
            "ISSEI_HOME".into(),
            dir.join("issei-home").display().to_string(),
        ),
        (
            "KLUG_HOME".into(),
            dir.join("klug-home").display().to_string(),
        ),
        (
            "XDG_CONFIG_HOME".into(),
            home.join(".config").display().to_string(),
        ),
        (
            "XDG_DATA_HOME".into(),
            home.join(".local/share").display().to_string(),
        ),
        (
            "XDG_CACHE_HOME".into(),
            home.join(".cache").display().to_string(),
        ),
        ("XDG_RUNTIME_DIR".into(), run.display().to_string()),
        ("ISSEI_TEST_KEY".into(), "0123456789abcdef".repeat(4)),
        ("ISSEI_LOGIN_SHELL".into(), "/bin/sh".into()),
        ("ISSEI_KLUDGE_COMMAND".into(), "issei-no-kludge-here".into()),
        ("ISSEI_GH_COMMAND".into(), "issei-no-gh-here".into()),
        ("UV_OFFLINE".into(), "1".into()),
        // Empty unsets: the app's own .venv, never one from outside.
        ("UV_PROJECT_ENVIRONMENT".into(), String::new()),
        ("VIRTUAL_ENV".into(), String::new()),
    ];
    // A debug build seals its key to this recipient (its test fixture),
    // never `~/.klugutils/recovery.pub`.
    let recovery = Path::new(&issei)
        .ancestors()
        .nth(3)
        .map(|r| r.join("tests/fixtures/recovery.pub"));
    if let Some(r) = recovery.filter(|r| r.exists()) {
        env.push(("DHISHUMB_RECOVERY_PUB".into(), r.display().to_string()));
    }
    let proj = dir.join("acme");
    for (app, server, _) in apps {
        let d = proj.join(app);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("pyproject.toml"),
            format!(
                "[project]\nname = \"{app}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.9\"\ndependencies = []\n"
            ),
        )
        .unwrap();
        fs::write(d.join("server.py"), server).unwrap();
        fs::write(d.join(".env.example"), "LOG_LEVEL=INFO\nAPP_NAME=x\n").unwrap();
        fs::write(d.join(".env"), LIVE_ENV_FILE).unwrap();
        std::os::unix::fs::symlink(&venv, d.join(".venv")).unwrap();
    }
    let issei_run = |args: &[&str], stdin: Option<&str>| {
        use std::io::Write as _;
        let mut c = std::process::Command::new(&issei);
        c.args(args)
            .current_dir(dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        kludge_tab_api::apply_env(&mut c, &env);
        let mut child = c.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            input.write_all(s.as_bytes()).unwrap();
        }
        drop(input);
        let o = child.wait_with_output().unwrap();
        assert!(
            o.status.success(),
            "issei {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    };
    issei_run(&["add", &proj.display().to_string()], None);
    for (app, _, port) in apps {
        issei_run(
            &["env", "set", "acme", app, "local", "PORT"],
            Some(&port.to_string()),
        );
    }
    Some(Live { issei, env, proj })
}

/// `issei launch` started by the tab, under the live env.
fn live_open(fx: &mut Fx, live: &Live) {
    fx.tab.ctx.set_child_env(live.env.clone());
    fx.tab.project_events_base = Some(fx.dir.join("run"));
    fx.tab.debug_project_open(DebugProjectOpen {
        project: Some("acme".into()),
        issei: Some(live.issei.clone()),
        ..Default::default()
    });
    assert!(fx.tab.project.is_some(), "{}", status(&fx.tab));
}

/// The pids Issei said it spawned.
fn live_pids(tab: &EditorTab) -> Vec<i32> {
    let p = tab.project.as_ref().unwrap();
    let log = lock_log_of(p);
    log.since(0)
        .0
        .into_iter()
        .filter_map(|e| match e {
            crate::debug_launch::Ev::Spawned { pid: Some(pid), .. } => Some(pid as i32),
            _ => None,
        })
        .collect()
}

fn lock_log_of(
    p: &crate::debug_project::ProjectSession,
) -> std::sync::MutexGuard<'_, crate::debug_launch::LaunchLog> {
    p.launch
        .as_ref()
        .unwrap()
        .log
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// After `down`: Issei reaped (`exit`: `exit 0` after a stop, `exit 1`
/// after a failed app), its events file gone, no app process left, every
/// `.env` back as the user had it.
fn live_check_down(
    fx: &mut Fx,
    live: &Live,
    exit: &str,
    (apps, pids): (&[&str], &[i32]),
    events: &Path,
) {
    wait(&mut fx.tab, "issei reaped", |t| {
        t.project
            .as_ref()
            .is_some_and(|p| lock_log_of(p).exited.is_some())
    });
    let exited = lock_log_of(fx.tab.project.as_ref().unwrap()).exited.clone();
    assert_eq!(exited.as_deref(), Some(exit), "{}", status(&fx.tab));
    wait(&mut fx.tab, "the events file removed", |_| !events.exists());
    for &pid in pids {
        // SAFETY: signal 0 only checks the pid.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "app pid {pid} still running");
    }
    for app in apps {
        let text = fs::read_to_string(live.proj.join(app).join(".env")).unwrap();
        assert_eq!(text, LIVE_ENV_FILE, "{app}/.env restored");
    }
}

const LIVE_API: &str = r#"import logging
import os
import time

logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s %(message)s")
log = logging.getLogger("api")
log.info("configured at import (LOG_LEVEL=%s)", os.environ.get("LOG_LEVEL"))


def tick(n):
    return n + 1


def main():
    log.info("api listening on 127.0.0.1:%s", os.environ.get("PORT"))
    n = 0
    while True:
        n = tick(n)
        time.sleep(0.2)


if __name__ == "__main__":
    main()
"#;

/// The line of `return n + 1` in [`LIVE_API`].
const LIVE_API_TICK: u32 = 11;

/// Live, ignored by default: a real `issei launch --mode debug` of a
/// work-shaped project whose app configures logging at import, logs a
/// start-up line, then loops. Needs `KLUDGE_LIVE_PYTHON` (a venv's python
/// with debugpy) and `KLUDGE_LIVE_ISSEI` (a DEBUG build of issei, see
/// [`live_setup`]). The start-up lines are in Output by the time the
/// debugger is attached, a breakpoint in `tick` stops, `<leader> d q`
/// brings `down`, the `.env` is the user's again, the events file is gone
/// and no app process is left.
#[test]
#[ignore]
fn live_issei_launch_shows_the_startup_line_and_stops() {
    let mut fx = fixture("proj-live");
    let dir = fx.dir.clone();
    let Some(live) = live_setup(&dir, &[("api", LIVE_API, 18800)]) else {
        return;
    };
    live_open(&mut fx, &live);
    let events = fx
        .tab
        .project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .events
        .clone();
    wait(&mut fx.tab, "attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps.first().is_some_and(|a| a.link == Link::Attached))
    });
    // Issei wrote both lines before `debug_ready`: they are there now.
    let text = output(&fx.tab);
    assert!(
        text.contains("INFO api configured at import (LOG_LEVEL=DEBUG)"),
        "{text}"
    );
    assert!(
        text.contains("INFO api api listening on 127.0.0.1:18800"),
        "{text}"
    );
    assert!(
        project_header(&fx.tab).contains("1 api [attached]"),
        "{}",
        project_header(&fx.tab)
    );
    // The set's root is the app's folder, its entry the server file.
    let app = live.proj.join("api").join("server.py");
    let set = fx.tab.debug_set.as_ref().unwrap();
    assert_eq!(Path::new(&set.apps[0].cfg.root), live.proj.join("api"));
    assert_eq!(
        set.apps[0].cfg.entry.as_deref().map(Path::new),
        Some(app.as_path())
    );
    fx.tab.open_path(&app);
    fx.tab.toggle_breakpoint(&app, LIVE_API_TICK);
    fx.tab.push_breakpoints_for(&app);
    wait(
        &mut fx.tab,
        "the stop in tick",
        |t| matches!(&t.dap_state, DapState::Stopped { line: Some(l), .. } if *l == LIVE_API_TICK),
    );
    assert!(
        project_header(&fx.tab).contains("1 api [stopped]"),
        "{}",
        project_header(&fx.tab)
    );
    let pids = live_pids(&fx.tab);
    assert_eq!(pids.len(), 1, "{pids:?}");
    feed(&mut fx.tab, " dq");
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    live_check_down(&mut fx, &live, "exit 0", (&["api"], &pids), &events);
    let st = status(&fx.tab);
    assert!(st.contains("apps stopped, .env files restored"), "{st}");
    assert!(
        project_header(&fx.tab).contains("1 api [stopped]"),
        "{}",
        project_header(&fx.tab)
    );
    let issei = fx.tab.project.as_ref().unwrap().issei_text();
    assert!(issei.contains("stopping (SIGTERM)"), "{issei}");
    assert!(issei.contains("teardown: stopped"), "{issei}");
}

/// Live, ignored by default (8.19.1): the client goes away (a pane closed,
/// the client killed) - `Tab::client_detached` then `client_gone` with the
/// apps running and the debugger attached. One SIGTERM, Issei tears down:
/// exit 0, no app process left, the `.env` the user's again, the events
/// file gone.
#[test]
#[ignore]
fn live_issei_the_client_going_stops_the_apps_and_restores_the_env() {
    let mut fx = fixture("proj-live-gone");
    let dir = fx.dir.clone();
    let Some(live) = live_setup(&dir, &[("api", LIVE_API, 18820)]) else {
        return;
    };
    fx.tab
        .set_debug_board(Arc::new(debug_set::DebugSetBoard::default()));
    live_open(&mut fx, &live);
    let events = fx
        .tab
        .project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .events
        .clone();
    wait(&mut fx.tab, "attached", |t| {
        t.debug_set
            .as_ref()
            .is_some_and(|s| s.apps.first().is_some_and(|a| a.link == Link::Attached))
    });
    let pids = live_pids(&fx.tab);
    assert_eq!(pids.len(), 1, "{pids:?}");
    // While it runs the .env is Issei's, not the user's.
    let during = fs::read_to_string(live.proj.join("api").join(".env")).unwrap();
    eprintln!(
        "api/.env while running differs from the user's: {}",
        during != LIVE_ENV_FILE
    );

    fx.tab.client_detached();
    fx.tab.client_gone();
    let h = handle_of(&fx.tab);
    assert_eq!(h.terms(), 1);
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    live_check_down(&mut fx, &live, "exit 0", (&["api"], &pids), &events);
    let issei = fx.tab.project.as_ref().unwrap().issei_text();
    assert!(issei.contains("stopping (SIGTERM)"), "{issei}");
    assert!(issei.contains("teardown: stopped"), "{issei}");
}

/// Live, ignored by default: a project whose `worker` cannot import a
/// package. Issei says it failed and takes the launch down: the header
/// reads `[failed]`, Output shows the worker's traceback, the status
/// names it (the api's exit in the teardown does not bury it), and the
/// `.env` files come back.
#[test]
#[ignore]
fn live_issei_a_failing_app_shows_failed_with_its_lines() {
    let mut fx = fixture("proj-live-fail");
    let dir = fx.dir.clone();
    let worker = "import logging\n\nlogging.basicConfig(level=logging.INFO)\nlogging.getLogger(\"worker\").info(\"worker starting\")\nimport redis_that_is_not_installed  # noqa: E402,F401\n";
    let Some(live) = live_setup(&dir, &[("api", LIVE_API, 18810), ("worker", worker, 18811)])
    else {
        return;
    };
    live_open(&mut fx, &live);
    let events = fx
        .tab
        .project
        .as_ref()
        .unwrap()
        .launch
        .as_ref()
        .unwrap()
        .events
        .clone();
    wait(&mut fx.tab, "down", |t| t.project.as_ref().unwrap().down);
    let pids = live_pids(&fx.tab);
    assert_eq!(pids.len(), 2, "{pids:?}");
    live_check_down(
        &mut fx,
        &live,
        "exit 1",
        (&["api", "worker"], &pids),
        &events,
    );
    let header = project_header(&fx.tab);
    assert!(header.contains("worker [failed]"), "{header}");
    assert!(header.contains("api [stopped]"), "{header}");
    let p = fx.tab.project.as_ref().unwrap();
    assert_eq!(p.tab, BottomTab::Output);
    // Output shows the worker: its own source, or the front app when the
    // worker's debugger listened first and the set put it in front.
    // (Seen live: worker's debugpy listened, so it was attached and
    // front when it failed.)
    let shown = match &p.source {
        Source::App(a) => Some(a.clone()),
        Source::Front => fx.tab.project_front_id(p),
        Source::All => None,
    };
    assert_eq!(shown.as_deref(), Some("worker"), "{:?}", p.source);
    let text = output(&fx.tab);
    assert!(text.contains("worker starting"), "{text}");
    assert!(
        text.contains("ModuleNotFoundError: No module named 'redis_that_is_not_installed'"),
        "{text}"
    );
    let st = status(&fx.tab);
    assert!(st.contains("worker failed"), "{st}");
    let issei = p.issei_text();
    assert!(
        issei.contains("teardown: service exited (worker)"),
        "{issei}"
    );
}
