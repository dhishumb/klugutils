//! A running Ply too old to switch to the new build in place
//! (src/plyrestart.rs): the yes, the no, no terminal, klug inside Ply, a
//! new build that can't read its key, a daemon that doesn't stop or come
//! back, a store still locked, and the Linux `--upgrade`. The daemon,
//! its restart and `ply store` are the fake probe's; the installer is a
//! fake that speaks Ply's `klug-signal:` lines. Nothing here signals a
//! process or touches the real HOME.

mod common;

use std::rc::Rc;

use common::*;

/// Ply's installer, faked: with `~/old-plyd` (a running plyd that can't
/// switch) its --migrate (and, with `~/linux`, its --upgrade) waits: exit
/// 75 and the signal line. Under KLUG_PLY_RESTART=1 it installs and says
/// whether the new plyd reads the key (`~/key-unreadable`: it can't, and
/// the previous build stays). `~/order` notes each run.
const INSTALLER: &str = r#"#!/bin/sh
set -e
name=$(basename "$(pwd)")
v=$(cat VERSION)
mode=install
for a in "$@"; do
  case "$a" in --upgrade) mode=upgrade ;; --migrate) mode=migrate ;; esac
done
echo "$name $mode${KLUG_PLY_RESTART:+ for-restart}" >> "$HOME/order"
if [ "$name" = ply ] && [ -f "$HOME/old-plyd" ] && [ -z "${KLUG_PLY_RESTART:-}" ] \
   && { [ "$mode" = migrate ] || [ -f "$HOME/linux" ]; }; then
  echo "--migrate: the running plyd (pid 4242) can't switch to a new build in place" >&2
  echo "nothing was changed" >&2
  echo "klug-signal: ply-restart-needed pid=4242 shells=3 why=plyd 1.9.0 predates switching in place (2.0.0)"
  exit 75
fi
new="$KLUG_HOME/data/$name"
if [ "$mode" = migrate ] && [ -d "$HOME/.$name" ] && [ ! -L "$HOME/.$name" ]; then
  mkdir -p "$KLUG_HOME/data"
  mv "$HOME/.$name" "$new"
  if [ "$name" = ply ]; then date +%s > "$new/migrated-at"; ln -s "$new" "$HOME/.ply"; fi
fi
mkdir -p target/release "$HOME/bin"
echo built > "target/release/$name"
if [ -n "${KLUG_PLY_RESTART:-}" ] && [ -f "$HOME/key-unreadable" ]; then
  echo "the new plyd can't read the session state's key: no access" >&2
  echo "klug-signal: ply-key-unreadable restored=1"
  exit 1
fi
printf '#!/bin/sh\necho "%s %s"\n' "$name" "$v" > "$HOME/bin/$name"
chmod +x "$HOME/bin/$name"
if [ -n "${KLUG_PLY_RESTART:-}" ]; then echo "klug-signal: ply-key-ok"; fi
"#;

const MANIFEST: &str = r#"[klug]
order = ["ply", "pluck"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v3.16.2"
binaries = ["~/bin/ply"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
build = ["sh", "-c", "mkdir -p target && echo built > target/built"]
apps = ["$APP_DIR/Plyterm.app"]
config = ["~/.ply/config.toml", "~/.ply", "$KLUG_HOME/data/ply/config.toml", "$KLUG_HOME/data/ply"]

[tenant.pluck]
upstream = "none"
tag = "v3.38.4"
binaries = ["~/bin/pluck"]
version = ["~/bin/pluck", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
build = ["sh", "-c", "mkdir -p target && echo built > target/built"]
config = ["~/.pluck/config.json", "~/.pluck", "$KLUG_HOME/data/pluck/config.json", "$KLUG_HOME/data/pluck"]
"#;

/// The work Mac of 2026-12-02: Ply and Pluck at their pins in their old
/// folders, and a plyd that can't switch in place holding three shells.
fn work_mac() -> Fixture {
    let mut f = Fixture::with_installer(
        MANIFEST,
        &[("ply", "3.16.2"), ("pluck", "3.38.4")],
        INSTALLER,
    );
    f.set_env("KLUG_SCRATCH", "1");
    let h = f.home().to_path_buf();
    write(&h.join(".ply/config.toml"), "ply = 1\n");
    write(&h.join(".pluck/config.json"), "{}\n");
    f.outside("ply", "3.16.2");
    f.outside("pluck", "3.38.4");
    write(&h.join("old-plyd"), "4242\n");
    // The restart: the old plyd goes, a new one comes up.
    let h2 = h.clone();
    *f.fake.on_ply_restart.borrow_mut() = Some(Rc::new(move |_st: &FakeState| {
        let _ = std::fs::remove_file(h2.join("old-plyd"));
    }));
    f
}

fn order(f: &Fixture) -> Vec<String> {
    std::fs::read_to_string(f.home().join("order"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn ending(out: &str) -> &str {
    &out[out
        .rfind("\n== klug ")
        .unwrap_or_else(|| panic!("no ending:\n{out}"))
        + 1..]
}

fn store_says(f: &Fixture, verb: &str, text: &str) {
    f.fake
        .ply_store
        .borrow_mut()
        .insert(verb.to_string(), text.to_string());
}

const OPEN: &str = "state: open, 3 sessions (/h/.ply/state.db)\nkey: keychain, account db-key\n";

#[test]
fn yes_installs_proves_restarts_checks_and_moves_ply() {
    let f = work_mac();
    store_says(&f, "status", OPEN);
    f.terminal(true);
    f.answer(&["yes"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 0, "{out}");
    // What is true, in plain words, before the question.
    assert!(
        out.contains("ply: the running Ply is too old to switch to the new build while it runs (plyd pid 4242: plyd 1.9.0 predates switching in place (2.0.0)).\n  It holds 3 shells. Restarting Ply ends the programs running in its panes;\n  sessions, layouts and scrollback come back from disk.\nRestart Ply now (ends 3 shells)? [y/N] "),
        "{out}"
    );
    // Install with the proof first, the restart only after it, then the
    // refused --migrate again.
    assert_eq!(
        order(&f),
        [
            "ply migrate",
            "ply upgrade for-restart",
            "ply migrate",
            "pluck migrate"
        ],
        "{out}"
    );
    assert_eq!(
        f.fake.actions(),
        ["ply restart 4242", "ply store status"],
        "{out}"
    );
    let r = f.fake.ply_restarts.borrow()[0].clone();
    assert_eq!(r.pid, 4242);
    assert!(
        r.ply.ends_with("bin/ply") && r.plyd.ends_with("bin/plyd"),
        "{r:?}"
    );
    assert!(r.scratch);
    assert!(
        out.contains("  ok: the new build is installed and its plyd reads the session state's key\nply: 2/3 restarting Ply"),
        "{out}"
    );
    assert!(
        out.contains("  ok: plyd is up; the session state is open (3 sessions (/h/.ply/state.db))"),
        "{out}"
    );
    assert!(
        out.contains("  ply: its --migrate again, on the restarted daemon"),
        "{out}"
    );
    assert!(f.ctx.klug_home.join("data/ply/config.toml").is_file());
    let end = ending(&out);
    assert_eq!(
        end,
        "== klug update: the end\n  ply      ok 3.16.2, moved into the new layout\n  pluck    ok 3.38.4, moved into the new layout\nnext: nothing more to do\n",
        "{out}"
    );
    // klug report finds the ending afterwards.
    let rep = f.ok(&["report"]);
    assert!(rep.contains("its ending:\n  "), "{rep}");
    assert!(rep.contains("  next: nothing more to do"), "{rep}");
}

#[test]
fn no_ends_no_shell_and_says_to_do_it_under_klug() {
    let f = work_mac();
    store_says(&f, "status", OPEN);
    f.terminal(true);
    f.answer(&["n"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Restart Ply now (ends 3 shells)? [y/N] "),
        "{out}"
    );
    assert!(
        out.contains("  Not restarted (you said no).\n  Nothing was restarted; every shell keeps running, and Ply was not upgraded or moved.\n  To do it: run `./klug update` again at a terminal and answer yes.\n"),
        "{out}"
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    // Ply waits; the others went on.
    assert_eq!(order(&f), ["ply migrate", "pluck migrate"], "{out}");
    assert!(f.home().join(".ply").is_dir());
    assert!(f.ctx.klug_home.join("data/pluck/config.json").is_file());
    let end = ending(&out);
    assert!(
        end.contains(
            "  ply      waiting: the running Ply must restart (ends 3 shells); not done\n"
        ),
        "{end}"
    );
    assert!(
        end.contains("  pluck    ok 3.38.4, moved into the new layout\n"),
        "{end}"
    );
    assert!(
        end.contains("  needs you: ply: a restart of Ply under klug (ends 3 shells; sessions come back): run `./klug update` again at a terminal and answer yes.\n"),
        "{end}"
    );
    assert!(
        end.ends_with(
            "next: ./klug update   (at a terminal outside Ply; answer yes to restart Ply)\n"
        ),
        "{end}"
    );
    // Never the bare installer.
    assert!(!out.contains("scripts/install.sh --upgrade"), "{out}");
}

#[test]
fn away_from_a_terminal_nothing_is_asked_or_restarted() {
    let f = work_mac();
    f.answer(&["yes"]);
    let (code, out) = f.klug(&["migrate", "--allow-unreleased"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  klug is not at a terminal, so it asks nothing and ends no shell.\n"),
        "{out}"
    );
    assert!(!out.contains("[y/N]"), "{out}");
    // The scripted yes was never read.
    assert_eq!(
        f.answers.0.borrow().front().map(String::as_str),
        Some("yes")
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert!(
        out.contains("To do it: run `./klug migrate` again at a terminal and answer yes."),
        "{out}"
    );
    assert!(
        ending(&out).ends_with(
            "next: ./klug migrate   (at a terminal outside Ply; answer yes to restart Ply)\n"
        ),
        "{out}"
    );
}

#[test]
fn inside_one_of_plys_shells_klug_asks_nothing() {
    let f = work_mac();
    *f.fake.ancestors.borrow_mut() = Some(vec![900, 4242, 1]);
    f.terminal(true);
    f.answer(&["yes"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("[y/N]"), "{out}");
    assert!(
        out.contains("klug runs in one of Ply's own shells (under plyd 4242), so a restart would end klug half way."),
        "{out}"
    );
    assert!(
        out.contains("To do it: open Terminal (not Plyterm), `cd "),
        "{out}"
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    // ps gave no answer: just as careful.
    *f.fake.ancestors.borrow_mut() = None;
    let (_, out) = f.klug(&["update"]);
    assert!(
        out.contains("klug can't tell whether it runs in one of Ply's own shells"),
        "{out}"
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
}

#[test]
fn a_new_build_that_cant_read_the_key_restarts_nothing() {
    let f = work_mac();
    write(&f.home().join("key-unreadable"), "");
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 1, "{out}");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert_eq!(
        order(&f),
        ["ply migrate", "ply upgrade for-restart"],
        "{out}"
    );
    assert!(f.home().join("old-plyd").exists());
    let end = ending(&out);
    assert!(
        end.contains("  ply      FAILED: the new plyd can't read the session state's key, so nothing was restarted; every shell still runs, and the previous build is back (log: "),
        "{end}"
    );
    assert!(
        end.contains("  pluck    not run: ply failed first\n"),
        "{end}"
    );
    assert!(
        end.ends_with("next: ./klug update   (at a terminal: type your login keychain password when klug asks, or Always Allow when macOS asks)\n"),
        "{end}"
    );
}

#[test]
fn a_daemon_that_doesnt_stop_or_come_back_is_said_plainly() {
    // It doesn't stop.
    let f = work_mac();
    *f.fake.ply_restart_error.borrow_mut() =
        Some("plyd (pid 4242) is still running 10 s after SIGTERM".to_string());
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 1, "{out}");
    let end = ending(&out);
    assert!(
        end.contains("  ply      FAILED: the restart stopped: plyd (pid 4242) is still running 10 s after SIGTERM."),
        "{end}"
    );
    assert!(
        end.contains("next: ./klug update   (once plyd 4242 is gone: `ps -p 4242`)"),
        "{end}"
    );

    // It stops, but no plyd answers afterwards (bounded: nothing really waits).
    let f = work_mac();
    f.fake.ply_relaunch.set(true);
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(f.fake.slept.get(), 15 + 10, "{out}");
    assert_eq!(
        f.fake.actions(),
        [
            "ply restart 4242",
            "ply store status",
            "ply store status",
            "ply store status"
        ]
    );
    let end = ending(&out);
    assert!(
        end.contains("  ply      FAILED: plyd did not come back after the restart; the sessions are safe on disk in ~/.ply (log: "),
        "{end}"
    );
    assert!(
        end.ends_with("next: open Plyterm (or run ~/bin/ply), then ./klug update\n"),
        "{end}"
    );
}

#[test]
fn a_locked_store_gets_one_unlock() {
    // The unlock opens it: the run carries on.
    let f = work_mac();
    store_says(
        &f,
        "status",
        "state: locked: the key isn't readable by this build\n",
    );
    *f.fake.on_ply_unlock.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        st.ply_store
            .borrow_mut()
            .insert("status".to_string(), OPEN.to_string());
    }));
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  plyd is up, but the session state is locked (the key isn't readable by this build); running `~/bin/ply store unlock` once\n  ok: the session state is open (3 sessions"),
        "{out}"
    );
    assert_eq!(
        f.fake.actions(),
        [
            "ply restart 4242",
            "ply store status",
            "ply store unlock",
            "ply store status"
        ]
    );
    assert!(f.ctx.klug_home.join("data/ply").is_dir());

    // Still locked: stop, the sessions are safe, and the one command.
    let f = work_mac();
    store_says(&f, "status", "state: locked: no access\n");
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(
        order(&f),
        ["ply migrate", "ply upgrade for-restart"],
        "{out}"
    );
    let end = ending(&out);
    assert!(
        end.contains("  ply      FAILED: Ply restarted on the new build, but its session state is still locked; the sessions are safe on disk in ~/.ply (log: "),
        "{end}"
    );
    assert!(
        end.ends_with(
            "next: ~/bin/ply store unlock   (macOS may ask: Always Allow; then ./klug update)\n"
        ),
        "{end}"
    );
}

#[test]
fn on_linux_a_waiting_upgrade_is_the_restart_too() {
    // Ply already moved; its --upgrade waits for the old daemon (Linux).
    let mut f = work_mac();
    f.ctx.os = "linux".to_string();
    let h = f.home().to_path_buf();
    std::fs::remove_dir_all(h.join(".ply")).unwrap();
    std::fs::remove_dir_all(h.join(".pluck")).unwrap();
    write(&f.ctx.klug_home.join("data/ply/config.toml"), "ply = 1\n");
    write(&f.ctx.klug_home.join("data/pluck/config.json"), "{}\n");
    f.outside("ply", "3.15.0");
    write(&h.join("linux"), "");
    store_says(&f, "status", OPEN);
    f.set_env("XDG_RUNTIME_DIR", &h.join("run").display().to_string());
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["update"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        order(&f),
        ["ply upgrade", "ply upgrade for-restart"],
        "{out}"
    );
    assert_eq!(f.fake.actions(), ["ply restart 4242", "ply store status"]);
    let end = ending(&out);
    assert!(end.contains("  ply      ok 3.16.2\n"), "{end}");
    assert!(end.ends_with("next: nothing more to do\n"), "{end}");
}
