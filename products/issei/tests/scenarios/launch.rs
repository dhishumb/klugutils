//! `issei launch`: the apps come up, their output shows, and every way
//! the launch ends - SIGTERM, Ctrl-C at a terminal, its parent dying, a
//! kill -9 followed by `issei restore` - leaves no process group and
//! every file of the project as it was.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::common::*;

/// The promise (CLAUDE.md, "The supervisor owns every child"): the apps
/// come up, their output is shown, and SIGTERM kills every app's process
/// group and puts the project back file for file - the `.env` issei
/// wrote in each app folder gone, the project's own `.env` byte for
/// byte.
#[test]
fn a_launch_brings_every_app_up_and_sigterm_puts_everything_back() {
    let h = Home::new("launch-sigterm");
    let acme = Acme::new(&h);
    let before = acme.files();

    let mut l = h.launch(&["acme"]);
    l.wait_type("all_up");
    assert!(port_open(acme.api_port) && port_open(acme.worker_port));
    let out = l.stdout();
    assert!(
        out.contains(&format!("api           | api serving on {}", acme.api_port))
            && out.contains("worker        | worker serving on"),
        "each app's output, under its name:\n{out}"
    );
    // While it runs: one `.env` per app folder, the owner's alone.
    for app in ["api", "worker"] {
        let f = acme.root.join(app).join(".env");
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", f.display());
    }
    let spawned = l.spawned();
    assert_eq!(spawned.len(), 2);

    assert_eq!(l.term(), Some(0), "stderr:\n{}", l.stderr());
    groups_gone(&spawned);
    assert!(!port_open(acme.api_port) && !port_open(acme.worker_port));
    assert_eq!(acme.files(), before, "the project's files after the run");
    assert_eq!(acme.dotenv(), DOTENV);
    let down = l.events().pop().unwrap();
    assert_eq!(down["type"], "down", "the events end with down");
    assert_eq!(down["restored"], 2);
    drop(l);
    h.finish();
}

/// The same at a terminal: the launch draws each app's lines, Ctrl-C
/// stops it, and the terminal is handed back as it was.
#[test]
fn ctrl_c_at_a_terminal_stops_the_launch_and_gives_the_terminal_back() {
    let h = Home::new("launch-ctrl-c");
    let acme = Acme::new(&h);
    let before = acme.files();
    let mut t = h.s.term(
        &h.bin,
        &["launch", "acme"],
        &h.path("home"),
        &TermOptions {
            rows: 40,
            cols: 140,
            answer_queries: true,
        },
    );
    t.wait_text("all apps are up (Ctrl-C stops them)", REACT);
    t.wait_until("api's line under its name", REACT, |s| {
        s.find("api serving on")
            .is_some_and(|(r, _)| s.row(r).starts_with("api "))
    });
    let pids: Vec<u32> = procs::children_of(t.pid().unwrap());
    assert_eq!(pids.len(), 2, "two apps under issei: {pids:?}");

    t.send(ctrl('c'));
    t.wait_text("stopped; 2 .env file(s) restored", REACT);
    assert_eq!(t.wait_exit(REACT), Some(0));
    for p in &pids {
        assert!(procs::group_gone_within(*p, REACT), "group {p} still runs");
    }
    assert_eq!(acme.files(), before);
    // The line discipline as a shell expects it (cooked, echoing).
    if let Some(m) = t.try_tty_modes() {
        assert!(m.echo && m.canonical, "{m:?}");
    }
    drop(t);
    h.finish();
}

/// A headless launch whose parent dies (Pluck quit, a Ply pane closed)
/// stops its apps and puts the files back (CLAUDE.md: "in a headless
/// launch also when the parent dies (ppid changes)").
#[test]
fn a_headless_launch_stops_when_its_parent_dies() {
    let h = Home::new("launch-orphaned");
    let acme = Acme::new(&h);
    let before = acme.files();
    let events = h.path("events.jsonl");
    let ev = events.display().to_string();
    let out = h.path("launch.out").display().to_string();
    // A parent that starts issei with its output in a file (so no
    // reader goes away when the parent does) and waits.
    let bin = h.bin.display().to_string();
    let mut parent =
        h.s.std_command(
            Path::new("/bin/sh"),
            &[
                "-c",
                "\"$0\" launch acme --events \"$1\" >\"$2\" 2>&1 & wait",
                &bin,
                &ev,
                &out,
            ],
            &h.path("home"),
        )
        .spawn()
        .unwrap();
    wait_for("all_up", REACT, || {
        read_events(&events).iter().any(|e| e["type"] == "all_up")
    });
    let spawned: Vec<u32> = read_events(&events)
        .iter()
        .filter(|e| e["type"] == "spawned")
        .filter_map(|e| e["pid"].as_u64().map(|p| p as u32))
        .collect();
    assert_eq!(spawned.len(), 2);

    procs::signal(parent.id(), klug_scenario::libc::SIGKILL);
    let _ = parent.wait();
    wait_for("down after the parent died", REACT, || {
        read_events(&events).iter().any(|e| e["type"] == "down")
    });
    for p in &spawned {
        assert!(procs::group_gone_within(*p, REACT), "group {p} still runs");
    }
    assert_eq!(acme.files(), before);
    // `down` is its last line, written just before it exits: give the
    // exit the same time as everything else (`finish` names it if not).
    poll_until(REACT, || h.s.leftovers().is_empty());
    h.finish();
}

/// Reported in 5.0.0: `issei launch … > /dev/null` with no terminal
/// stopped at once - macOS's `poll` says `POLLNVAL` for /dev/null, which
/// was taken for a reader that went away. It keeps running until it is
/// told to stop.
#[test]
fn a_launch_with_stdout_on_dev_null_keeps_running() {
    let h = Home::new("launch-dev-null");
    let _acme = Acme::new(&h);
    let events = h.path("events.jsonl");
    let ev = events.display().to_string();
    let mut child =
        h.s.std_command(
            &h.bin,
            &["launch", "acme", "--events", &ev],
            &h.path("home"),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::open("/dev/null").unwrap())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_for("all_up (or the end)", REACT, || {
        read_events(&events)
            .iter()
            .any(|e| e["type"] == "all_up" || e["type"] == "down")
    });
    // The bug stopped it on its own ("stdout closed"); our SIGTERM must
    // be what stops it.
    procs::signal(child.id(), klug_scenario::libc::SIGTERM);
    let _ = child.wait();
    let all = read_events(&events);
    let stopping: Vec<_> = all.iter().filter(|e| e["type"] == "stopping").collect();
    assert_eq!(
        stopping.len(),
        1,
        "stopped by our SIGTERM, not on its own:\n{}",
        all.iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(stopping[0]["signal"], "SIGTERM");
    h.finish();
}

/// An issei killed with -9 cannot clean up: its apps keep running and
/// their `.env` files stay. `issei restore` stops the groups it
/// journaled and puts the files back (CLAUDE.md: "issei restore acts
/// only on runs whose issei is gone").
#[test]
fn restore_undoes_a_launch_that_was_killed() {
    let h = Home::new("launch-restore");
    let acme = Acme::new(&h);
    let before = acme.files();
    let mut l = h.launch(&["acme"]);
    l.wait_type("all_up");
    let spawned = l.spawned();
    procs::signal(l.pid(), klug_scenario::libc::SIGKILL);
    assert_eq!(l.wait(), None, "killed by a signal");
    // Nothing tore down: the apps still serve and the files are issei's.
    assert!(port_open(acme.api_port));
    assert!(acme.root.join("api/.env").exists());

    let out = h.ok(&["restore"]);
    groups_gone(&spawned);
    assert_eq!(acme.files(), before, "restore said:\n{out}");
    assert_eq!(acme.dotenv(), DOTENV);
    drop(l);
    h.finish();
}

/// Reported in 5.0.0: a run profile waited forever on a "task" that keeps
/// running (a worker guessed a task), so the apps after it never
/// started. After the *task settle* time it is taken as a service, one
/// line says so, and the next app starts.
#[test]
fn a_task_that_keeps_running_is_taken_as_a_service_and_the_next_app_starts() {
    let h = Home::new("launch-task-settle");
    // A worker that keeps running and never opens its port (one that
    // answers on it is promoted at once, another path).
    let _acme = Acme::with(&h, Behaves::Serves, Behaves::Lingers);
    h.ok(&["app", "set", "acme", "worker", "--role", "task"]);
    h.ok(&["settings", "set", "task-settle-s", "1"]);
    h.ok(&["profile", "save", "stack", "acme", "--apps", "worker,api"]);

    let mut l = h.launch(&["--profile", "stack"]);
    let all_up = l.wait_event("all_up (or the end)", |e| {
        e["type"] == "all_up" || e["type"] == "down"
    });
    assert_eq!(all_up["type"], "all_up", "{}", l.stderr());
    let order: Vec<String> = l.spawned().into_iter().map(|(a, _)| a).collect();
    assert_eq!(order, ["worker", "api"], "the profile's order");
    let out = l.stdout();
    assert!(
        out.contains("worker: still running after 1s; treating it as a service"),
        "{out}"
    );
    let spawned = l.spawned();
    assert_eq!(l.term(), Some(0));
    groups_gone(&spawned);
    drop(l);
    h.finish();
}
