//! `ply run` as a launcher uses it, and what `ply ls --json` then says.

use crate::common::*;
use crate::window::Window;

/// `ply run --new` makes a session holding just the command, in `--cwd`,
/// labelled `--title`, its tab named `--tab-title`; `--json` says where.
/// `ply ls --json` then lists that pane in that tab with that label and
/// folder, running (not idle), no window open and none focused
/// (`windows_open` and `focused_at` 0). A plain run prints only the id and
/// looks a bare command name up on the caller's `PATH`.
#[test]
fn run_puts_the_pane_where_ls_json_then_finds_it() {
    let p = Ply::started("run_ls");
    let waiter = p.waiter();
    let proj = p.path("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj = proj.display().to_string();
    let out = p.json(&[
        "run",
        "work",
        "--new",
        "--no-window",
        "--json",
        "--title",
        "job",
        "--tab-title",
        "build",
        "--cwd",
        &proj,
        "--",
        &waiter,
        &p.arg("go"),
    ]);
    assert_eq!(
        (&out["session"], &out["tab"]),
        (&"work".into(), &0.into()),
        "{out}"
    );
    let id = out["pane"].as_u64().unwrap();

    let ls = p.ls();
    let s = session(&ls, "work").expect("work listed");
    assert_eq!(s["live"], true, "{s}");
    assert_eq!(s["windows_open"], 0, "{s}");
    assert_eq!(s["focused_at"], 0, "{s}");
    assert_eq!(
        s["tabs"].as_array().unwrap().len(),
        1,
        "only the command: {s}"
    );
    assert_eq!(s["tabs"][0]["name"], "build", "{s}");
    let (_, tab, info) = pane(&ls, id).unwrap();
    assert_eq!(tab, 0);
    assert_eq!(info["name"], "job", "{info}");
    assert_eq!(info["cwd"], proj.as_str(), "{info}");
    assert_eq!(info["idle"], false, "{info}");
    assert_eq!(info["focused"], true, "{info}");
    assert_eq!(info["floating"], false, "{info}");

    // Plain: the id alone, in a new tab of the same session.
    let plain = p.ok(&["run", "work", "--no-window", "--", "waiter", &p.arg("go")]);
    let id2: u64 = plain.trim().parse().unwrap_or_else(|_| panic!("{plain:?}"));
    assert_eq!(tabs(&p.ls(), "work"), vec![vec![id], vec![id2]]);

    // Both end when their cue comes; the session with them.
    p.touch("go");
    wait_for("the session to end with its commands", REACT, || {
        session(&p.ls(), "work").is_none_or(|s| s["live"] == false)
    });
    p.finish();
}

/// A refused run changes nothing and says why: a session that does not
/// exist (without `--new`), `--at` a pane of another session or under
/// another label, a bad flag. Exit 1, `Error: ...` on stderr; no pane, no
/// session appears.
#[test]
fn a_refused_run_creates_nothing() {
    let p = Ply::started("run_refused");
    let waiter = p.waiter();
    let go = p.arg("go");
    let e = p.refused(&["run", "nope", "--no-window", "--", &waiter, &go]);
    assert!(e.contains("no such session: nope"), "{e}");
    assert!(session(&p.ls(), "nope").is_none());

    let a = p.run("work", &["--new", "--title", "build"], &[&waiter, &go]);
    p.run("other", &["--new"], &[&waiter, &go]);
    let shape = |ls: &serde_json::Value| {
        (
            tabs(ls, "work"),
            tabs(ls, "other"),
            ls.as_array().map(Vec::len),
        )
    };
    let before = shape(&p.ls());
    let at = a.to_string();
    let e = p.refused(&[
        "run",
        "other",
        "--no-window",
        "--split",
        "right",
        "--at",
        &at,
        "--",
        &waiter,
        &go,
    ]);
    assert!(
        e.contains(&format!("pane {a} is in session work, not other")),
        "{e}"
    );
    let e = p.refused(&[
        "run",
        "work",
        "--no-window",
        "--split",
        "right",
        "--at",
        &at,
        "--at-title",
        "web",
        "--",
        &waiter,
        &go,
    ]);
    assert!(
        e.contains(&format!("pane {a} is named \"build\", not \"web\"")),
        "{e}"
    );
    let out = p.ply(&[
        "run",
        "work",
        "--no-window",
        "--split",
        "sideways",
        "--",
        &waiter,
    ]);
    assert_eq!(out.code, Some(1), "{out:?}");
    assert_eq!(shape(&p.ls()), before, "a refused run changed something");
    p.touch("go");
    p.finish();
}

/// Pluck's debug tab, built from the command line: a manual tab for the
/// app, the debugger to its left at 65% `--at` the app's pane (named by
/// `--at-title`), a shell under the app. The window attached after sees
/// that tree, and each pane is the size its place gives it.
#[test]
fn split_at_builds_the_layout_a_launcher_asks_for() {
    let p = Ply::started("split_at");
    let waiter = p.waiter();
    let go = p.arg("go");
    let app = p.run(
        "debug",
        &["--new", "--tab", "--tiling", "manual", "--title", "app"],
        &[&waiter, &go],
    );
    let at = app.to_string();
    let dbg = p.run(
        "debug",
        &[
            "--split",
            "left",
            "--size",
            "65%",
            "--at",
            &at,
            "--at-title",
            "app",
            "--title",
            "kludge",
        ],
        &[&waiter, &go],
    );
    let sh = p.run("debug", &["--split", "down", "--at", &at], &[&waiter, &go]);
    let mut listed = tabs(&p.ls(), "debug");
    listed.iter_mut().for_each(|t| t.sort());
    assert_eq!(listed, vec![vec![app, dbg, sh]], "one tab, three panes");

    let w = Window::attach(&p, "debug", 100, 30);
    w.wait("the debug tab's tree", REACT, |h| {
        (h.tabs() == vec![vec![dbg, app, sh]]).then_some(())
    });
    let (d, a, s) = w.wait("all three sized", REACT, |h| {
        let get = |id| h.sizes.get(&ply_protocol::PaneId(id)).copied();
        Some((get(dbg)?, get(app)?, get(sh)?))
    });
    // (rows, cols): the debugger 65% of the width and all the height;
    // the app and the shell share the rest, one above the other.
    assert!((63..=66).contains(&d.1) && d.0 == 30, "debugger {d:?}");
    assert!(
        a.1 == s.1 && a.1 + d.1 >= 99 && a.0 + s.0 >= 29,
        "app {a:?}, shell {s:?}"
    );
    drop(w);
    p.touch("go");
    p.finish();
}
