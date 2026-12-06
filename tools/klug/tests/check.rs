//! `klug check` and the closing check of `klug update`: the three cases
//! that left machines half-updated (2026-12), each with what klug now
//! repairs by itself and what it leaves to the owner when it can't.
//! Against fake products in a temp repo; the probe is faked: nothing is
//! quit, started or signalled, and every move happens in the temp HOME.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;

/// Ermine (an app and two launchers), Tatami (a CLI and its daemon, a
/// launchd agent) and Yoink (its 1.x copy a known leftover). No Keychain
/// items, so a test may say a person is at the terminal.
const MANIFEST: &str = r#"[klug]
order = ["tatami", "ermine", "yoink"]
# Never the real /Applications: ~/Global stands for it.
app_dirs = ["~/Global", "~/Applications"]

[tenant.tatami]
upstream = "none"
tag = "v1.7.3"
binaries = ["~/bin/tatami", "~/bin/tatamid"]
version = ["~/bin/tatami", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["com.vgupta.tatami"]
daemon = "~/bin/tatamid"

[tenant.ermine]
upstream = "none"
tag = "v3.7.2"
binaries = ["~/bin/ermine", "~/bin/ermine-cli"]
version = ["~/bin/ermine", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
apps = ["$APP_DIR/Ermine.app"]

[tenant.yoink]
upstream = "none"
tag = "v2.1.1"
binaries = ["~/bin/yoink"]
version = ["~/bin/yoink", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
leftovers = ["~/.cargo/bin/yoink"]
"#;

/// Installed at their pins by klug, each in the new layout, Ermine's app
/// in klug's app folder (~/Applications), nothing running.
fn machine() -> Fixture {
    let mut f = Fixture::with(
        MANIFEST,
        &[("tatami", "1.7.3"), ("ermine", "3.7.2"), ("yoink", "2.1.1")],
    );
    let h = f.home().to_path_buf();
    f.set_env("APP_DIR", &h.join("Applications").display().to_string());
    // What the fake installers don't write, there first so klug records it.
    executable(&h.join("bin/tatamid"), "#!/bin/sh\necho tatamid 1.7.3\n");
    executable(
        &h.join("bin/ermine-cli"),
        "#!/bin/sh\necho ermine-cli 3.7.2\n",
    );
    executable(&app(&f, "Applications"), "#!/bin/sh\n");
    f.ok(&["install"]);
    for t in ["tatami", "ermine", "yoink"] {
        let new = f.ctx.klug_home.join("data").join(t);
        write(&new.join("store.db"), "store\n");
    }
    f
}

/// `~/<dir>/Ermine.app/Contents/MacOS/ermine`.
fn app(f: &Fixture, dir: &str) -> PathBuf {
    f.home().join(dir).join("Ermine.app/Contents/MacOS/ermine")
}

fn data(f: &Fixture, t: &str) -> PathBuf {
    f.ctx.klug_home.join("data").join(t)
}

/// Sets a file's modification time to `secs` (unix).
fn touch(p: &Path, secs: i64) {
    let t = std::time::UNIX_EPOCH + Duration::from_secs(secs as u64);
    let f = if p.is_dir() {
        std::fs::File::open(p).unwrap()
    } else {
        std::fs::File::options().write(true).open(p).unwrap()
    };
    f.set_modified(t).unwrap();
}

fn now() -> i64 {
    klug::util::now_secs()
}

/// klug moved Ermine `days` ago: its `migrated-at`, and everything in the
/// new folder no newer than that.
fn moved(f: &Fixture, t: &str, days: i64) {
    let at = now() - days * 86_400;
    let new = data(f, t);
    write(&new.join("migrated-at"), &format!("{at}\n"));
    for e in std::fs::read_dir(&new).unwrap().flatten() {
        touch(&e.path(), at);
    }
}

/// The ending block (from `== klug ...: the end`).
fn ending(out: &str) -> &str {
    &out[out.find(": the end").expect("an ending")..]
}

fn aside_of(f: &Fixture, t: &str) -> Vec<PathBuf> {
    let dir = f.ctx.klug_home.join("aside");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(&format!("{t}-")))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

// ---------------------------------------------------------------- clean

#[test]
fn a_clean_machine_is_all_ok_and_exits_0() {
    let f = machine();
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("tatami   ok  1.7.3"), "{out}");
    assert!(out.contains("ermine   ok  3.7.2"), "{out}");
    assert!(out.contains("yoink    ok  2.1.1"), "{out}");
    assert!(!out.contains("fix:"), "{out}");
    // The closing phase of an update says so, and changes nothing.
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains(". check"), "{out}");
    assert!(
        out.contains("every selected product: one copy, running what is installed"),
        "{out}"
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    // JSON, as status has it.
    let (code, out) = f.klug(&["check", "--json"]);
    assert_eq!(code, 0);
    let rows: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    assert!(rows.iter().all(|r| r["ok"] == true), "{out}");
}

// ---------------------------------------------------------------- case 1

/// The work Mac: Ermine moved to data/ermine; an older Ermine.app in the
/// system folder (not writable) has since made a new ~/.ermine and runs
/// on it.
fn work_mac(f: &Fixture) -> PathBuf {
    let h = f.home().to_path_buf();
    moved(f, "ermine", 3);
    let old = h.join(".ermine");
    write(&old.join("store.db"), "two days of browsing\n");
    // Its profile lock names the browser holding it (host-pid).
    std::fs::create_dir_all(old.join("cache/cef")).unwrap();
    std::os::unix::fs::symlink("work-mac-4242", old.join("cache/cef/SingletonLock")).unwrap();
    executable(&app(f, "Global"), "#!/bin/sh\n");
    f.fake.not_writable.borrow_mut().insert(h.join("Global"));
    // Nor is the bundle this user's.
    f.fake
        .not_writable
        .borrow_mut()
        .insert(h.join("Global/Ermine.app"));
    f.fake.procs(&[(4242, &app(f, "Global"))]);
    old
}

#[test]
fn work_mac_a_stray_ermine_on_a_new_old_folder_is_quit_and_the_folder_moved_aside() {
    let f = machine();
    let h = f.home().to_path_buf();
    let old = work_mac(&f);

    // By hand: read-only, every finding with its fix.
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("a second Ermine.app is at ~/Global/Ermine.app (running, pid 4242); klug's is ~/Applications/Ermine.app"),
        "{out}"
    );
    assert!(out.contains("sudo mv"), "{out}");
    assert!(
        out.contains("ermine runs from ~/Global/Ermine.app (pid 4242), not from klug's ~/Applications/Ermine.app"),
        "{out}"
    );
    assert!(out.contains("~/.ermine is there beside"), "{out}");
    assert!(out.contains("looks in use"), "{out}");
    assert!(
        out.contains("ermine may be running on it (pid 4242)"),
        "{out}"
    );
    assert!(old.exists());
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());

    // The update: before, "both the old and the new folder exist for
    // ermine" stopped everything. Now the others go on and the check
    // asks once (Enter: Ermine reopens where it was), quits the stray
    // copy its own way, opens klug's, and moves ~/.ermine aside.
    write(&f.product("yoink").join("NEWS"), "fix\n");
    f.commit("yoink fix");
    f.terminal(true);
    f.answer(&[""]);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        !out.contains("both the old and the new folder exist"),
        "{out}"
    );
    assert!(out.contains("ok: yoink 2.1.1"), "{out}");
    assert!(out.contains("Restart ermine now? [Y/n]"), "{out}");
    assert!(out.contains("it reopens where it was"), "{out}");
    let acts = f.fake.actions();
    assert!(
        acts.contains(&format!(
            "run ERMINE_DIR={} ermine-cli call quit",
            old.display()
        )),
        "{acts:?}"
    );
    assert!(acts.contains(&"wait [4242]".to_string()), "{acts:?}");
    assert!(
        acts.iter()
            .any(|a| a.starts_with(&format!("start {}", app(&f, "Applications").display()))),
        "{acts:?}"
    );
    assert!(!old.exists(), "{out}");
    let put = aside_of(&f, "ermine");
    assert_eq!(put.len(), 1, "{put:?}");
    assert_eq!(
        std::fs::read_to_string(put[0].join(".ermine/store.db")).unwrap(),
        "two days of browsing\n"
    );
    assert!(
        out.contains(&format!(
            "ermine: moved ~/.ermine to {}",
            put[0].join(".ermine").display()
        )),
        "{out}"
    );
    assert!(out.contains("; ermine uses "), "{out}");
    let end = ending(&out);
    assert!(end.contains("repaired: ermine: moved ~/.ermine"), "{end}");
    assert!(end.contains("repaired: ermine: quit (pid 4242)"), "{end}");
    // The copy in the system folder is not klug's to move: its command.
    assert!(end.contains("needs you: a second Ermine.app"), "{end}");
    assert!(
        end.contains(&format!(
            "sudo mv '{}'",
            h.join("Global/Ermine.app").display()
        )),
        "{end}"
    );

    // Idempotent: the next run finds only that copy, and moves nothing.
    let before = f.fake.actions().len();
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(!out.contains(".ermine is there"), "{out}");
    assert!(!out.contains("runs from"), "{out}");
    assert!(
        out.contains("a second Ermine.app is at ~/Global/Ermine.app; klug's"),
        "{out}"
    );
    assert_eq!(f.fake.actions().len(), before);
}

/// The work Mac as it really was: no admin rights, so the system folder
/// cannot be changed, but the old bundle in it is the user's own. klug
/// empties it (no sudo, no question: nothing runs from it).
#[test]
fn an_owned_stray_app_in_a_folder_that_cannot_be_changed_is_emptied() {
    let f = machine();
    let h = f.home().to_path_buf();
    executable(&app(&f, "Global"), "#!/bin/sh\n");
    f.fake.not_writable.borrow_mut().insert(h.join("Global"));

    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("a second Ermine.app is at ~/Global/Ermine.app"),
        "{out}"
    );
    assert!(!out.contains("sudo"), "{out}");
    assert!(out.contains("fix: mkdir -p "), "{out}");

    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("sudo"), "{out}");
    let put = aside_of(&f, "ermine");
    assert_eq!(put.len(), 1, "{put:?}");
    assert!(put[0].join("Ermine.app/Contents/MacOS/ermine").is_file());
    assert!(h.join("Global/Ermine.app").is_dir());
    assert!(!h.join("Global/Ermine.app/Contents").exists());
    let end = ending(&out);
    assert!(
        end.contains("repaired: ermine: moved ~/Global/Ermine.app/Contents"),
        "{end}"
    );
    assert!(
        end.contains("the empty Ermine.app left there opens nothing"),
        "{end}"
    );
    assert!(!end.contains("needs you"), "{end}");

    // The shell left behind is not a second copy.
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("ermine   ok  3.7.2"), "{out}");
}

#[test]
fn away_from_a_terminal_nothing_is_restarted_and_the_restart_is_owed() {
    let f = machine();
    let old = work_mac(&f);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains("klug is not at a terminal"), "{out}");
    assert!(old.exists());
    assert!(
        !f.fake
            .actions()
            .iter()
            .any(|a| a.starts_with("run ") || a.starts_with("rename")),
        "{:?}",
        f.fake.actions()
    );
    let end = ending(&out);
    assert!(end.contains("needs you: ermine: restart owed"), "{end}");
    assert!(
        end.contains("next: ./klug update   (at a terminal; answer yes to restart)"),
        "{end}"
    );
}

#[test]
fn a_stray_copy_that_will_not_quit_is_left_running_and_its_folder_stays() {
    let f = machine();
    let old = work_mac(&f);
    f.fake.stays.borrow_mut().insert(4242);
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull"]);
    assert!(old.exists(), "{out}");
    assert!(
        !f.fake
            .actions()
            .iter()
            .any(|a| a.starts_with("start ") || a.starts_with("rename")),
        "{:?}",
        f.fake.actions()
    );
    let end = ending(&out);
    assert!(
        end.contains("did not quit within 15s and was not killed"),
        "{end}"
    );
    assert!(end.contains("not moved: ermine still runs on it"), "{end}");
}

#[test]
fn no_repair_only_reports() {
    let f = machine();
    let old = work_mac(&f);
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull", "--no-repair"]);
    assert!(
        out.contains("check (--no-repair: it only reports)"),
        "{out}"
    );
    assert!(old.exists());
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert!(
        ending(&out).contains("needs you: ~/.ermine is there beside"),
        "{out}"
    );
}

#[test]
fn a_leftover_old_folder_nothing_runs_on_is_moved_aside_without_a_question() {
    let f = machine();
    moved(&f, "yoink", 9);
    let old = f.home().join(".yoink");
    write(&old.join("config.toml"), "x = 1\n");
    touch(&old.join("config.toml"), now() - 20 * 86_400);
    touch(&old, now() - 20 * 86_400);
    let (code, out) = f.klug(&["check", "yoink"]);
    assert_eq!(code, 1);
    assert!(out.contains("looks like a leftover"), "{out}");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("Restart"), "{out}");
    assert!(!old.exists(), "{out}");
    assert!(
        ending(&out).contains("repaired: yoink: moved ~/.yoink to "),
        "{out}"
    );
    assert!(f.klug(&["check"]).0 == 0);
}

#[test]
fn an_old_folder_on_another_disk_is_left_and_named() {
    let f = machine();
    moved(&f, "yoink", 9);
    let old = f.home().join(".yoink");
    write(&old.join("config.toml"), "x = 1\n");
    f.fake.other_disk.borrow_mut().insert(old.clone());
    let out = f.ok(&["update", "--no-pull"]);
    assert!(old.exists());
    let end = ending(&out);
    assert!(
        end.contains("not moved: ~/.yoink is on another disk"),
        "{end}"
    );
    assert!(
        end.contains(&format!("fix: mv '{}'", old.display())),
        "{end}"
    );
    // Nothing half-made is left in the aside folder.
    assert!(aside_of(&f, "yoink").is_empty());
}

#[test]
fn an_old_folder_klug_never_moved_is_only_named() {
    let f = machine();
    // No migrated-at and no migrate run: klug can't say this is a leftover.
    let old = f.home().join(".yoink");
    write(&old.join("vault.db"), "v\n");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(old.exists());
    assert!(
        ending(&out).contains("needs you: ~/.yoink is there beside"),
        "{out}"
    );
}

/// Files still in the old folder with no new one: moving them ended (the
/// `last-migrate` tag). check names it with that pointer, update leaves
/// the product alone (its installer never runs) and the others go on.
#[test]
fn an_old_folder_with_no_new_one_is_named_with_the_way_to_move_it() {
    let f = machine();
    std::fs::remove_dir_all(data(&f, "yoink")).unwrap();
    let old = f.home().join(".yoink");
    write(&old.join("vault.db"), "v\n");
    let pointer = "yoink: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.";
    let (code, out) = f.klug(&["check", "yoink"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("yoink's files are still in ~/.yoink and "),
        "{out}"
    );
    assert!(out.contains(&format!("    fix: {pointer}\n")), "{out}");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(old.join("vault.db").is_file());
    assert!(!data(&f, "yoink").exists());
    assert!(aside_of(&f, "yoink").is_empty());
    let end = ending(&out);
    assert!(
        end.contains("  yoink    not run: its files are still in ~/.yoink\n"),
        "{end}"
    );
    assert!(end.contains(&format!("needs you: {pointer}\n")), "{end}");
    // One needs-you line: the closing check's finding has the same fix.
    assert_eq!(end.matches("needs you: ").count(), 1, "{end}");
    // A symlink where the old folder was (megabox's ~/.ply) is not one.
    std::fs::remove_dir_all(&old).unwrap();
    write(&data(&f, "yoink").join("vault.db"), "v\n");
    std::os::unix::fs::symlink(data(&f, "yoink"), &old).unwrap();
    let (_, out) = f.klug(&["check", "yoink"]);
    assert!(!out.contains("still in"), "{out}");
}

/// A scratch run (KLUG_SCRATCH=1) on the user's Mac shares /Applications
/// with the user: the copies there are the user's own. It never names them
/// as strays, and never moves one into its scratch root (whose teardown
/// deletes it).
#[test]
fn a_scratch_run_never_touches_an_app_outside_its_home() {
    let mut f = machine();
    // "/Applications" outside the scratch HOME, holding a real-looking app.
    let shared = f.root.join("SharedApplications");
    let theirs = shared.join("Ermine.app/Contents/MacOS/ermine");
    executable(&theirs, "#!/bin/sh\n");
    f.manifest(&MANIFEST.replace(
        "app_dirs = [\"~/Global\", \"~/Applications\"]",
        &format!("app_dirs = [\"{}\", \"~/Applications\"]", shared.display()),
    ));
    f.commit("app_dirs outside HOME");
    // A real run names it, and would move it aside.
    let (code, out) = f.klug(&["check", "ermine"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("a second Ermine.app is at "), "{out}");
    // A scratch run neither names nor moves it.
    f.set_env("KLUG_SCRATCH", "1");
    let (code, out) = f.klug(&["check", "ermine"]);
    assert_eq!(code, 0, "{out}");
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull", "--allow-unreleased"]);
    assert!(theirs.is_file(), "{out}");
    assert!(aside_of(&f, "ermine").is_empty(), "{out}");
}

/// `<root>/recovery.pub` missing while the old one is there: every product
/// reads only the first now, so update copies it (its mode kept, the old
/// one never removed); `--no-repair` and check by hand only say so.
#[test]
fn a_missing_root_recovery_pub_is_copied_from_the_old_one() {
    use std::os::unix::fs::PermissionsExt;
    let f = machine();
    let old = f.home().join(".config/dhishumb/recovery.pub");
    let new = f.ctx.klug_home.join("recovery.pub");
    write(&old, "age1recipient\n");
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("recovery.pub:\n  "), "{out}");
    assert!(out.contains("    fix: cp -p '"), "{out}");
    assert!(!new.exists());
    let out = f.ok(&["update", "--no-pull", "--no-repair"]);
    assert!(!new.exists(), "{out}");
    assert!(ending(&out).contains("needs you: "), "{out}");
    let out = f.ok(&["update", "--no-pull"]);
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "age1recipient\n");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&new), 0o644, "{out}");
    assert!(old.is_file(), "the old one is kept");
    assert!(
        ending(&out).contains("repaired: recovery.pub: copied ~/.config/dhishumb/recovery.pub to "),
        "{out}"
    );
    assert_eq!(f.klug(&["check"]).0, 0);
    // A 0600 one stays 0600; an existing root file is never replaced.
    std::fs::remove_file(&new).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o600)).unwrap();
    f.ok(&["update", "--no-pull"]);
    assert_eq!(mode(&new), 0o600);
    write(&new, "someone else\n");
    assert_eq!(f.klug(&["check"]).0, 0);
    f.ok(&["update", "--no-pull"]);
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "someone else\n");
}

// ---------------------------------------------------------------- case 2

#[test]
fn a_second_app_copy_outside_klugs_folder_is_moved_aside_when_nothing_runs_it() {
    let f = machine();
    // The home Mac kept an Ermine.app in ~/Global from before klug chose
    // ~/Applications; it does not run, and its folder is writable.
    executable(&app(&f, "Global"), "#!/bin/sh\n");
    let stray = f.home().join("Global/Ermine.app");
    let (code, out) = f.klug(&["check", "ermine"]);
    assert_eq!(code, 1);
    assert!(
        out.contains(
            "a second Ermine.app is at ~/Global/Ermine.app; klug's is ~/Applications/Ermine.app"
        ),
        "{out}"
    );
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!stray.exists(), "{out}");
    assert!(!out.contains("Restart"), "{out}");
    let put = aside_of(&f, "ermine");
    assert!(put[0].join("Global/Ermine.app").is_dir(), "{put:?}");
    assert!(
        ending(&out).contains("repaired: ermine: moved ~/Global/Ermine.app to "),
        "{out}"
    );
    assert_eq!(f.klug(&["check"]).0, 0);
}

#[test]
fn a_stray_command_is_moved_only_when_klug_put_it_there() {
    let f = machine();
    let h = f.home().to_path_buf();
    // Yoink 1.x's cargo copy: klug.toml names it.
    executable(&h.join(".cargo/bin/yoink"), "#!/bin/sh\necho yoink 1.2.0\n");
    // Someone's own tatami: klug never touches it.
    executable(&h.join(".local/bin/tatami"), "#!/bin/sh\necho mine\n");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!h.join(".cargo/bin/yoink").exists(), "{out}");
    assert!(h.join(".local/bin/tatami").exists(), "{out}");
    let end = ending(&out);
    assert!(
        end.contains("repaired: yoink: moved ~/.cargo/bin/yoink to "),
        "{end}"
    );
    assert!(
        end.contains("needs you: another `tatami` is at ~/.local/bin/tatami"),
        "{end}"
    );
    assert!(end.contains("klug did not put it there"), "{end}");
}

// ---------------------------------------------------------------- case 3

#[test]
fn a_running_tatamid_older_than_installed_is_restarted_by_launchd_on_a_yes() {
    let f = machine();
    let tatamid = f.home().join("bin/tatamid");
    f.fake.procs(&[(7905, &tatamid)]);
    f.fake.job("com.vgupta.tatami", Some(7905));
    f.fake.answer(
        "tatami ping",
        "pong: tatamid 1.7.2, Accessibility granted, 3 windows\n",
    );
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("the running tatamid (pid 7905) is 1.7.2; 1.7.3 is installed"),
        "{out}"
    );
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        f.fake
            .actions()
            .contains(&"kickstart com.vgupta.tatami".to_string()),
        "{out}"
    );
    assert!(
        ending(&out).contains("repaired: tatami: restarted by launchd (com.vgupta.tatami)"),
        "{out}"
    );
}

#[test]
fn on_linux_a_replaced_tatamid_is_only_ever_switched_in_place_by_its_installer() {
    let mut f = machine();
    f.ctx.os = "linux".to_string();
    // tatamid's file was replaced since it started (an install that could
    // not swap it): the kernel says `(deleted)`; ping can't be reached.
    let gone = format!("{} (deleted)", f.home().join("bin/tatamid").display());
    f.fake.procs(&[(812, Path::new(&gone))]);
    let (code, out) = f.klug(&["check", "tatami"]);
    assert_eq!(code, 1);
    assert!(
        out.contains(
            "the running tatamid (pid 812) runs a build that was replaced since it started"
        ),
        "{out}"
    );
    let before = std::fs::read_to_string(f.home().join("ran-tatami")).unwrap();
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull"]);
    // No question, no launchd, no quit: its installer, as an upgrade.
    assert!(!out.contains("Restart"), "{out}");
    assert!(
        !f.fake
            .actions()
            .iter()
            .any(|a| a.starts_with("kickstart") || a.starts_with("wait"))
    );
    let after = std::fs::read_to_string(f.home().join("ran-tatami")).unwrap();
    assert_eq!(after, format!("{before}--upgrade\n"), "{out}");
    assert!(
        ending(&out).contains("repaired: tatami: switched in place to the installed build"),
        "{out}"
    );
}

#[test]
fn a_running_ermine_older_than_installed_is_saved_quit_and_reopened_where_it_was() {
    let f = machine();
    f.fake.procs(&[(5150, &app(&f, "Applications"))]);
    f.fake.answer(
        "ermine-cli version",
        "ermine 3.7.1 (chromium 130, protocol 1); ermine-cli 3.7.2\n",
    );
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull"]);
    let acts = f.fake.actions();
    assert_eq!(
        acts,
        [
            "run ermine-cli :session-save --force --quiet _upgrade".to_string(),
            "run ermine-cli call quit".to_string(),
            "wait [5150]".to_string(),
            format!(
                "start {} :session-load --force --temp --delete _upgrade",
                app(&f, "Applications").display()
            ),
        ],
        "{out}"
    );
    assert!(
        ending(&out).contains("repaired: ermine: quit (pid 5150) and opened again"),
        "{out}"
    );
}

#[test]
fn a_stale_plyd_gets_plys_own_restart_question() {
    // Ply's own fixture: plyd counted stale by its installer.
    let manifest = r#"[klug]
order = ["ply"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v3.17.1"
binaries = ["~/bin/ply", "~/bin/plyd"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
"#;
    let f = Fixture::with(manifest, &[("ply", "3.17.1")]);
    f.ok(&["install"]);
    let plyd = f.home().join("bin/plyd");
    executable(&plyd, "#!/bin/sh\necho plyd 3.17.1\n");
    write(&f.home().join("bin/.plyd.stale-pids"), "2098\n");
    f.fake.procs(&[(2098, &plyd)]);
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("the running plyd (pid 2098) is an older build than the installed 3.17.1"),
        "{out}"
    );
    // Not at a terminal: Ply's own words, nothing restarted.
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        out.contains("ply: the running Ply is too old to switch"),
        "{out}"
    );
    assert!(f.fake.ply_restarts.borrow().is_empty());
    assert!(
        ending(&out).contains(
            "next: ./klug update   (at a terminal outside Ply; answer yes to restart Ply)"
        ),
        "{out}"
    );
}

/// Ply 3.20.0 on macOS: a window opened from Plyterm.app starts the plyd
/// beside it, so the stale daemon runs from inside the app, not from
/// ~/.local/bin; it is still Ply's, and still reported.
#[test]
fn a_stale_plyd_running_from_inside_plyterm_app_is_reported() {
    let manifest = r#"[klug]
order = ["ply"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v3.17.1"
binaries = ["~/bin/ply", "~/bin/plyd"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
apps = ["$APP_DIR/Plyterm.app"]
"#;
    let f = Fixture::with(manifest, &[("ply", "3.17.1")]);
    f.ok(&["install"]);
    let inside = f
        .home()
        .join("Applications/Plyterm.app/Contents/MacOS/plyd");
    executable(&inside, "#!/bin/sh\necho plyd 3.17.1\n");
    executable(
        &f.home().join("Applications/Plyterm.app/Contents/MacOS/ply"),
        "#!/bin/sh\necho ply 3.17.1\n",
    );
    write(&f.home().join("bin/.plyd.stale-pids"), "2098\n2099\n");
    let window = f.home().join("Applications/Plyterm.app/Contents/MacOS/ply");
    f.fake.procs(&[(2098, &inside), (2099, &window)]);
    let (code, out) = f.klug(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the running plyd (pid 2098) is an older build than the installed 3.17.1"),
        "{out}"
    );
    // The window inside the same app is not a daemon.
    assert!(!out.contains("pid 2098, 2099"), "{out}");
}

// ---------------------------------------------------------------- blocking

#[test]
fn a_product_with_both_folders_no_longer_blocks_the_others_and_is_updated_too() {
    let f = machine();
    // Ermine's old folder came back (no klug record of a move, so it is
    // only named), and both Ermine and Yoink have new code.
    write(&f.home().join(".ermine/config.toml"), "e = 1\n");
    write(&f.product("ermine").join("NEWS"), "fix\n");
    write(&f.product("yoink").join("NEWS"), "fix\n");
    f.commit("fixes");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("stopped"), "{out}");
    assert!(out.contains("ok: yoink 2.1.1"), "{out}");
    // Ermine uses the new folder when both are there: updated as usual.
    assert!(out.contains("ok: ermine 3.7.2"), "{out}");
    let runs = std::fs::read_to_string(f.home().join("ran-ermine")).unwrap();
    assert!(runs.ends_with("--upgrade\n"), "{runs}");
    assert!(f.home().join(".ermine/config.toml").exists());
    assert!(
        ending(&out).contains("needs you: ~/.ermine is there beside"),
        "{out}"
    );
}

// ---------------------------------------------------------------- bounded

#[test]
fn a_hung_product_cli_is_cannot_tell_within_the_bound() {
    let f = machine();
    executable(
        &f.home().join("bin/tatami"),
        "#!/bin/sh\nif [ \"$1\" = ping ]; then sleep 30; fi\necho \"tatami 1.7.3\"\n",
    );
    f.fake.real_asks.borrow_mut().insert("tatami".to_string());
    f.fake.procs(&[(7905, &f.home().join("bin/tatamid"))]);
    let start = Instant::now();
    let (code, out) = f.klug(&["check", "tatami"]);
    let took = start.elapsed();
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("cannot tell whether the running tatamid (pid 7905) is 1.7.3: `tatami ping` gave no answer within 3s"),
        "{out}"
    );
    assert!(took < Duration::from_secs(10), "took {took:?}");
}

// ---------------------------------------------------------------- kludge

/// Kludge (its server a daemon of the same binary) and Tatami; no
/// Keychain items, so a test may say a person is at the terminal.
const KLUDGE_MANIFEST: &str = r#"[klug]
order = ["kludge", "tatami"]
app_dirs = ["~/Applications"]

[tenant.kludge]
upstream = "none"
tag = "v8.11.1"
binaries = ["~/bin/kludge", "~/bin/kl"]
version = ["~/bin/kludge", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
sockets = ["~/.kludge/run/server.sock", "$KLUG_HOME/data/kludge/run/server.sock", "$XDG_RUNTIME_DIR/kludge/server.sock"]

[tenant.tatami]
upstream = "none"
tag = "v1.7.3"
binaries = ["~/bin/tatami", "~/bin/tatamid"]
version = ["~/bin/tatami", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["com.vgupta.tatami"]
daemon = "~/bin/tatamid"
"#;

/// Kludge 8.11.1 and Tatami 1.7.3 installed by klug, and a kludge server
/// (pid 4100) still running: what kludge 8.11.1's installer leaves under
/// klug when the server has sessions.
fn kludge_machine() -> Fixture {
    let f = Fixture::with(
        KLUDGE_MANIFEST,
        &[("kludge", "8.11.1"), ("tatami", "1.7.3")],
    );
    let h = f.home().to_path_buf();
    executable(&h.join("bin/tatamid"), "#!/bin/sh\necho tatamid 1.7.3\n");
    f.ok(&["install"]);
    for t in ["kludge", "tatami"] {
        write(&data(&f, t).join("store.db"), "store\n");
    }
    f.fake.procs(&[(4100, &h.join("bin/kludge"))]);
    f
}

const STALE_KLUDGE: &str = r#"{"server":{"pid":4100,"version":"8.11.0","protocol":26},"sessions":{"attached":0,"detached":2}}"#;

#[test]
fn a_stale_kludge_server_is_asked_about_once_default_no_and_restarted_its_own_way_on_y() {
    let f = kludge_machine();
    f.fake.answer("kludge server status --json", STALE_KLUDGE);
    let (code, out) = f.klug(&["check", "kludge"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the running kludge server (pid 4100) is 8.11.0; 8.11.1 is installed"),
        "{out}"
    );
    f.terminal(true);
    f.answer(&["y"]);
    let out = f.ok(&["update", "--no-pull"]);
    // Once, with what it costs, and no as the default: sessions end.
    assert_eq!(out.matches("Restart kludge now?").count(), 1, "{out}");
    assert!(out.contains("Restart kludge now? [y/N]"), "{out}");
    assert!(
        out.contains("its sessions end; unsaved editor buffers are lost"),
        "{out}"
    );
    assert!(
        f.fake
            .actions()
            .contains(&"run kludge server restart".to_string()),
        "{:?}",
        f.fake.actions()
    );
    assert!(
        ending(&out).contains("repaired: kludge: restarted (`~/bin/kludge server restart`)"),
        "{out}"
    );
}

#[test]
fn enter_at_the_kludge_question_restarts_nothing_and_the_restart_is_owed() {
    let f = kludge_machine();
    f.fake.answer("kludge server status --json", STALE_KLUDGE);
    f.terminal(true);
    f.answer(&[""]);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains("not restarted (you said no)"), "{out}");
    assert!(
        !f.fake.actions().iter().any(|a| a.starts_with("run ")),
        "{:?}",
        f.fake.actions()
    );
    assert!(
        ending(&out).contains("needs you: kludge: restart owed"),
        "{out}"
    );
}

#[test]
fn away_from_a_terminal_a_stale_kludge_server_is_a_restart_owed() {
    let f = kludge_machine();
    f.fake.answer("kludge server status --json", STALE_KLUDGE);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains("klug is not at a terminal"), "{out}");
    assert!(!f.fake.actions().iter().any(|a| a.starts_with("run ")));
    let end = ending(&out);
    assert!(end.contains("needs you: kludge: restart owed"), "{end}");
    assert!(
        end.contains("next: ./klug update   (at a terminal; answer yes to restart)"),
        "{end}"
    );
}

#[test]
fn a_kludge_server_on_another_protocol_is_found_by_its_server_json() {
    let f = kludge_machine();
    // The installed client is refused (no answer); the old server's own
    // file beside its socket names it.
    let meta = data(&f, "kludge").join("run/server.json");
    write(&meta, r#"{"pid":4100,"version":"8.10.2","protocol":25}"#);
    let (code, out) = f.klug(&["check", "kludge"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the running kludge server (pid 4100) is 8.10.2; 8.11.1 is installed"),
        "{out}"
    );
    f.set_restart_yes();
    f.ok(&["update", "--no-pull"]);
    assert!(
        f.fake
            .actions()
            .contains(&"run kludge server restart".to_string())
    );
}

#[test]
fn a_server_json_left_by_a_crash_names_nothing() {
    let f = kludge_machine();
    let meta = data(&f, "kludge").join("run/server.json");
    write(&meta, r#"{"pid":999999,"version":"8.10.2","protocol":25}"#);
    let (code, out) = f.klug(&["check", "kludge"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("cannot tell whether the running kludge (pid 4100) is 8.11.1"),
        "{out}"
    );
}

#[test]
fn kludge_with_a_product_that_comes_back_where_it_was_is_still_asked_default_no() {
    let f = kludge_machine();
    f.fake.answer("kludge server status --json", STALE_KLUDGE);
    let tatamid = f.home().join("bin/tatamid");
    f.fake
        .procs(&[(4100, &f.home().join("bin/kludge")), (7905, &tatamid)]);
    f.fake.job("com.vgupta.tatami", Some(7905));
    f.fake.answer(
        "tatami ping",
        "pong: tatamid 1.7.2, Accessibility granted, 3 windows\n",
    );
    f.terminal(true);
    f.answer(&[""]);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains("Restart kludge, tatami now? [y/N]"), "{out}");
    assert!(
        !f.fake
            .actions()
            .iter()
            .any(|a| a.starts_with("run ") || a.starts_with("kickstart")),
        "{:?}",
        f.fake.actions()
    );
}

#[test]
fn on_linux_a_stale_kludge_server_on_a_replaced_binary_is_one_finding_with_its_restart() {
    let mut f = kludge_machine();
    f.ctx.os = "linux".to_string();
    let gone = format!("{} (deleted)", f.home().join("bin/kludge").display());
    f.fake.procs(&[(4100, Path::new(&gone))]);
    f.fake.answer("kludge server status --json", STALE_KLUDGE);
    let (code, out) = f.klug(&["check", "kludge"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("the running kludge server (pid 4100) is 8.11.0; 8.11.1 is installed"),
        "{out}"
    );
    assert!(!out.contains("replaced since it started"), "{out}");
    f.set_restart_yes();
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        f.fake
            .actions()
            .contains(&"run kludge server restart".to_string()),
        "{out}"
    );
    assert!(!ending(&out).contains("needs you"), "{out}");
}
