//! The daemon's life from the command line: started by `ply` when none
//! answers, stopped by `ply daemon stop`, swapped in place.

use crate::common::*;

/// `ply daemon stop` refuses while panes run, and `--force` stops plyd
/// and everything it ran: a shell, a `ply run --keep` pane (the `ply
/// __keep` wrapper and its command) and a command run through `sh -c`.
/// An earlier builder saw `ply __keep` processes outlive `ply daemon stop
/// --force`: a closing pty hangs up only the pane's own process on macOS,
/// and `__keep` catches the hangup and waits on for a command nobody told.
#[test]
fn daemon_stop_force_leaves_no_process_behind() {
    let mut p = Ply::started("stop_force");
    let linger = p.linger();
    let shell = crate::window::Window::attach(&p, "sh", 80, 24);
    drop(shell);
    let kept = p.run("jobs", &["--new", "--keep"], &[&linger]);
    let sh_c = format!("{linger}; :");
    let wrapped = p.run("jobs", &[], &["/bin/sh", "-c", &sh_c]);
    // Both programs running under their panes before anything is stopped.
    wait_for("both lingers running", REACT, || {
        procs::pids_naming(&p.s.dir)
            .into_iter()
            .filter(|pid| procs::command_of(*pid).contains("bin/linger"))
            .count()
            >= 2
    });
    let ls = p.ls();
    assert!(
        pane(&ls, kept).is_some() && pane(&ls, wrapped).is_some(),
        "{ls}"
    );

    let e = p.refused(&["daemon", "stop"]);
    assert!(e.contains("running shells would end"), "{e}");
    assert!(session(&p.ls(), "jobs").is_some(), "refused, yet plyd went");

    p.track();
    p.ok(&["daemon", "stop", "--force"]);
    assert!(p.daemon_exits_within(REACT), "plyd did not exit");
    assert!(!p.sock.exists(), "plyd left its socket");
    let left = poll_until(secs(5), || {
        p.outlived().is_empty() && p.s.leftovers().is_empty()
    });
    assert!(
        left,
        "outlived plyd: {:?}; naming the folder: {:?}",
        p.outlived(),
        p.s.leftovers()
    );
    p.finish();
}

/// `ply daemon stop` with no daemon starts none; `ply ls --json` with
/// none starts the plyd beside `ply` and prints only JSON (2.8.0: its
/// "spawning daemon" log line went to stdout ahead of the JSON); `ply
/// daemon stop` then ends that daemon by its socket alone.
#[test]
fn ls_json_starts_the_plyd_beside_ply_and_prints_only_json() {
    let p = Ply::new("autostart");
    let out = p.ply(&["daemon", "stop"]);
    assert_eq!(out.code, Some(0), "{out:?}");
    assert!(out.stderr.contains("plyd isn't running"), "{out:?}");
    assert!(
        !p.sock.exists() && p.s.leftovers().is_empty(),
        "it started one"
    );

    let ls = p.ls();
    assert_eq!(ls, serde_json::json!([]), "a fresh plyd has no sessions");
    let plyd = p.s.leftovers();
    assert!(
        plyd.len() == 1 && plyd[0].1.starts_with(&p.plyd.display().to_string()),
        "the plyd `ply` started is not the one beside it: {plyd:?}"
    );

    p.ok(&["daemon", "stop"]);
    assert!(
        procs::gone_within(plyd[0].0, REACT),
        "plyd {:?} still running",
        plyd[0]
    );
    p.finish();
}

/// An in-place upgrade (SIGUSR1 to the exact pid, what the installer
/// sends) keeps every session: plyd's pid is the same, `ply ls --json`
/// lists the same panes, the program in one is the same process, and
/// `ply run` and `ply close-pane` work against the new image.
#[test]
fn a_hot_swap_keeps_the_panes_ply_ls_lists() {
    let p = Ply::started("hotswap");
    let pid_file = p.arg("pane.pid");
    let script = p.script("pidfile", "echo $$ > \"$1\"\nwhile :; do sleep 1; done\n");
    let id = p.run("hs", &["--new", "--title", "keeper"], &[&script, &pid_file]);
    wait_for("the pane's pid file", REACT, || {
        !p.read("pane.pid").is_empty()
    });
    let child: u32 = p.read("pane.pid").trim().parse().expect("a pid");
    let before = tabs(&p.ls(), "hs");

    let plyd = p.daemon_pid();
    procs::signal(plyd, libc::SIGUSR1);
    wait_for("plyd re-executed with --adopt", REACT, || {
        procs::command_of(plyd).contains("--adopt")
    });
    let ls = p.ls();
    assert_eq!(tabs(&ls, "hs"), before, "{ls}");
    let (_, _, info) = pane(&ls, id).expect("the pane after the swap");
    assert_eq!(info["name"], "keeper", "{info}");
    assert!(procs::alive(child), "the pane's program died in the swap");
    assert!(procs::alive(plyd), "plyd's pid changed");

    let waiter = p.waiter();
    let more = p.run("hs", &[], &[&waiter, &p.arg("never")]);
    assert_eq!(tabs(&p.ls(), "hs").len(), 2);
    p.ok(&["close-pane", &more.to_string(), "--session", "hs"]);
    wait_for("the new pane closed", REACT, || {
        pane(&p.ls(), more).is_none()
    });
    p.finish();
}
