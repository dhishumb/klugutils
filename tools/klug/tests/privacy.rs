//! `klug privacy` against a fake probe (docs/plans/grant-once.md, design
//! 4): no launchctl, tccutil, Settings or real daemon is touched. Two fake
//! tenants need Accessibility: `tat` (a bare daemon binary, like tatamid)
//! and `pl` (a daemon inside an app, like Pluck). Neither keeps Keychain
//! items, so a test may say a person is at the terminal.

mod common;

use std::path::PathBuf;
use std::rc::Rc;

use common::*;
use klug::probe::{Reset, tcc_reset_args};

const MANIFEST: &str = r#"[klug]
order = ["tat", "pl"]
app_dirs = ["~/Applications"]

[tenant.tat]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/tat"]
version = ["~/bin/tat", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["dev.test.tat"]
privacy = ["accessibility"]
privacy_id = "dev.test.tat"
privacy_ask = ["~/bin/tat", "ping"]
daemon = "~/bin/tatd"
logs = ["~/tat.log"]

[tenant.pl]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/pl"]
version = ["~/bin/pl", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["dev.test.pl"]
privacy = ["accessibility"]
privacy_id = "dev.test.pl"
privacy_ask = ["~/bin/pl", "status"]
daemon = "$APP_DIR/Pl.app/Contents/MacOS/pl"
logs = ["~/pl.log"]
"#;

const GRANTED: &str = "pong: tatd 1.0.0, Accessibility granted, 2 windows on 1 workspaces";
const NOT_GRANTED: &str = "pong: tatd 1.0.0, Accessibility NOT granted (System Settings → Privacy & Security → Accessibility → tatd), 0 windows";

fn fixture() -> Fixture {
    let mut f = Fixture::with(MANIFEST, &[("tat", "1.0.0"), ("pl", "1.0.0")]);
    f.set_env(
        "APP_DIR",
        &f.home().join("Applications").display().to_string(),
    );
    f
}

fn tatd(f: &Fixture) -> PathBuf {
    f.home().join("bin/tatd")
}

fn pl_daemon(f: &Fixture) -> PathBuf {
    f.home().join("Applications/Pl.app/Contents/MacOS/pl")
}

/// tat installed, its daemon pid 100 started by launchd, saying `answer`.
fn tat_running(f: &Fixture, answer: &str) {
    executable(&tatd(f), "#!/bin/sh\n");
    f.fake.answer("tat", answer);
    f.fake.job("dev.test.tat", Some(100));
    f.fake.procs(&[(100, &tatd(f))]);
}

fn json(f: &Fixture) -> Vec<serde_json::Value> {
    let (_, out) = f.klug(&["privacy", "status", "--json"]);
    serde_json::from_str(&out).unwrap()
}

// ---------------------------------------------------------------- status

#[test]
fn status_trusted_untrusted_outside_launchd_not_running_and_not_installed() {
    let f = fixture();
    // Nothing installed: both rows say so, and that is not a failure.
    let rows = json(&f);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["state"] == "not-installed"));
    assert_eq!(f.klug(&["privacy", "status"]).0, 0);

    // Trusted, started by launchd.
    tat_running(&f, GRANTED);
    let r = &json(&f)[0];
    assert_eq!(r["state"], "trusted");
    assert_eq!(r["trusted"], true);
    assert_eq!(r["launchd"], true);
    assert_eq!(r["pid"], 100);
    assert_eq!(r["signed"], "fake-codesign");
    let (code, out) = f.klug(&["privacy", "status"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("tat      accessibility  trusted          yes (pid 100)"),
        "{out}"
    );

    // Untrusted.
    f.fake.answer("tat", NOT_GRANTED);
    assert_eq!(json(&f)[0]["state"], "untrusted");
    let (code, out) = f.klug(&["privacy", "status"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("NOT trusted") && out.contains("`klug privacy fix` repairs tat"),
        "{out}"
    );

    // A terminal started it: what it says is the terminal's grant.
    f.fake.answer("tat", GRANTED);
    f.fake.procs(&[(200, &tatd(&f))]);
    f.fake.job("dev.test.tat", None);
    let r = &json(&f)[0];
    assert_eq!(r["state"], "outside-launchd");
    assert_eq!(r["launchd"], false);
    assert_eq!(r["pid"], 200);
    assert!(
        f.klug(&["privacy", "status"])
            .1
            .contains("no (pid 200; launchd's job isn't running)")
    );

    // Not running: no answer, no process.
    f.fake.asks.borrow_mut().clear();
    f.fake.procs(&[]);
    assert_eq!(json(&f)[0]["state"], "not-running");
    assert_eq!(f.klug(&["privacy", "status"]).0, 1);

    // An app's daemon that answers with its pid but names no grant (an
    // older build): unknown, with its log's last word as a hint.
    executable(&pl_daemon(&f), "#!/bin/sh\n");
    f.fake.answer("pl", "running\npid 300\nversion 0.9.0\n");
    f.fake.job("dev.test.pl", Some(300));
    write(
        &f.home().join("pl.log"),
        "2026-11-24 23:11:29.012 pl: accessibility: NOT trusted — enable it\n2026-11-24 23:12:00.000 pl: heartbeat\n",
    );
    let r = &json(&f)[1];
    assert_eq!(r["state"], "unknown");
    assert_eq!(r["launchd"], true);
    assert!(
        r["note"]
            .as_str()
            .unwrap()
            .contains("its log last said: 2026-11-24 23:11:29.012 pl: accessibility: NOT trusted"),
        "{r}"
    );
    assert!(f.fake.actions().is_empty(), "status only reads");
}

#[test]
fn status_json_is_stable() {
    let f = fixture();
    tat_running(&f, GRANTED);
    let (_, out) = f.klug(&["privacy", "status", "--json"]);
    let keys = [
        "tenant", "grant", "state", "trusted", "launchd", "pid", "job", "job_pid", "signed", "id",
        "daemon", "note",
    ];
    // The same keys in the same order, for every row.
    let first = out.split("},").next().unwrap();
    let mut at = 0;
    for k in keys {
        let i = first[at..]
            .find(&format!("\"{k}\":"))
            .unwrap_or_else(|| panic!("{k} missing or out of order:\n{out}"));
        at += i;
    }
    let rows: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    for r in &rows {
        assert_eq!(r.as_object().unwrap().len(), keys.len());
    }
    assert_eq!(rows[0]["job"], "dev.test.tat");
    assert_eq!(rows[0]["id"], "dev.test.tat");
    assert_eq!(rows[0]["daemon"], "~/bin/tatd");
    assert_eq!(rows[0]["grant"], "accessibility");
    assert_eq!(rows[1]["daemon"], "~/Applications/Pl.app/Contents/MacOS/pl");
}

// ---------------------------------------------------------------- fix

#[test]
fn fix_restarts_through_launchd_first_and_stops_there_when_that_was_enough() {
    let f = fixture();
    tat_running(&f, GRANTED);
    // A terminal started it.
    f.fake.job("dev.test.tat", None);
    f.fake.procs(&[(200, &tatd(&f))]);
    let path = tatd(&f);
    *f.fake.on_kick.borrow_mut() = Some(Rc::new(move |st: &FakeState| {
        st.job("dev.test.tat", Some(201));
        st.procs(&[(201, &path)]);
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tat"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(f.fake.actions(), ["kickstart dev.test.tat"]);
    assert!(
        out.contains("tat: was outside launchd; restarted through launchd (dev.test.tat)"),
        "{out}"
    );
    assert!(out.ends_with("tat: Accessibility granted\n"), "{out}");
}

#[test]
fn fix_resets_only_the_tenants_own_identifier_and_waits_for_the_grant() {
    let f = fixture();
    tat_running(&f, NOT_GRANTED);
    // pl is installed and untrusted too, but only tat is named.
    executable(&pl_daemon(&f), "#!/bin/sh\n");
    f.fake
        .answer("pl", "running\npid 300\naccessibility NOT granted\n");
    f.fake.job("dev.test.pl", Some(300));
    // The person clicks Allow 10 s into the wait.
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        if st.slept.get() >= 10 {
            st.answer("tat", GRANTED);
        }
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tat"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tat",
            "kickstart dev.test.tat",
            "open accessibility"
        ]
    );
    assert_eq!(f.fake.slept.get(), 10);
    assert!(
        out.contains("dropped macOS's old Accessibility row for dev.test.tat"),
        "{out}"
    );
    assert!(out.contains("allow tatd when macOS asks"), "{out}");
    assert!(out.ends_with("tat: Accessibility granted\n"), "{out}");
    // Every reset named one product's own identifier.
    for a in f.fake.actions() {
        if let Some(rest) = a.strip_prefix("tccutil reset Accessibility ") {
            assert_eq!(rest, "dev.test.tat");
        }
    }
}

#[test]
fn fix_gives_up_after_the_wait_with_a_line_saying_what_to_click() {
    let f = fixture();
    tat_running(&f, NOT_GRANTED);
    // A bare binary's row: tccutil can't find it by identifier.
    *f.fake.reset.borrow_mut() = Some(Reset::Unchanged(
        "tccutil: No such bundle identifier \"dev.test.tat\": The operation couldn't be completed."
            .to_string(),
    ));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tat"]);
    assert_eq!(code, 1, "{out}");
    // Nothing changed, so no restart up front: Settings, and the click by
    // hand; one restart at the end of the wait, in case the click was made
    // and the running daemon never saw it.
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tat",
            "open accessibility",
            "kickstart dev.test.tat"
        ]
    );
    assert_eq!(f.fake.slept.get(), 180);
    // The wait says what it waits for, how long is left, and that Ctrl+C
    // is safe.
    assert!(
        out.contains(
            "waiting up to 3 minutes for tatd to be allowed (`tat ping` is asked every 2 s)"
        ),
        "{out}"
    );
    assert!(out.contains("Ctrl+C is safe"), "{out}");
    for left in ["2:30", "2:00", "1:30", "1:00", "0:30"] {
        assert!(
            out.contains(&format!("  {left} left: `tat ping` says NOT trusted")),
            "{left}: {out}"
        );
    }
    assert!(
        out.contains("tccutil could not drop its old row (tccutil: No such bundle identifier"),
        "{out}"
    );
    let click = "in System Settings → Privacy & Security → Accessibility, remove tatd with −, then add ~/bin/tatd with +";
    assert!(
        out.contains(&format!("tat: {click} (opened for you)")),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "tat: still NOT granted after 3 minutes: {click}; then `klug privacy fix tat` again"
        )),
        "{out}"
    );
}

/// An app whose row tccutil can't reset even after LaunchServices was told
/// about it: no file picker. It is restarted so it asks macOS (and is
/// listed), and the person is told to switch it on, or to remove it with −
/// and press Enter, after which klug restarts it so it asks again.
#[test]
fn fix_names_the_app_for_a_daemon_inside_one_and_never_the_file_picker() {
    let f = fixture();
    executable(&pl_daemon(&f), "#!/bin/sh\n");
    f.fake
        .answer("pl", "running\npid 300\naccessibility NOT granted\n");
    f.fake.job("dev.test.pl", Some(300));
    *f.fake.reset.borrow_mut() = Some(Reset::Unchanged("no".to_string()));
    // The person removes the stale row and presses Enter 6 s in; the
    // restart that follows asks macOS, and Pl is allowed.
    let kicks = Rc::new(std::cell::Cell::new(0));
    let k = kicks.clone();
    *f.fake.on_kick.borrow_mut() = Some(Rc::new(move |st: &FakeState| {
        k.set(k.get() + 1);
        if k.get() == 2 {
            st.answer("pl", "running\npid 301\naccessibility granted\n");
            st.job("dev.test.pl", Some(301));
        }
    }));
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        if st.slept.get() == 6 {
            st.enter.set(true);
        }
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "pl"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("with +"), "{out}");
    assert!(
        out.contains("pl: switch Pl on in System Settings → Privacy & Security → Accessibility; if it is on already, select it, remove it with − and press Enter here (klug restarts Pl, and macOS asks again) (opened for you)"),
        "{out}"
    );
    let app = f.home().join("Applications/Pl.app");
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.pl".to_string(),
            format!("lsregister {}", app.display()),
            "tccutil reset Accessibility dev.test.pl".to_string(),
            "kickstart dev.test.pl".to_string(),
            "open accessibility".to_string(),
            "kickstart dev.test.pl".to_string(),
        ]
    );
    assert_eq!(f.fake.slept.get(), 6);
    assert!(
        out.contains(
            "pl: restarted Pl through launchd (dev.test.pl), so macOS's answer is read afresh"
        ),
        "{out}"
    );
    assert!(
        out.ends_with("  `pl status`: running\npl: Accessibility granted\n"),
        "{out}"
    );
}

/// tccutil finds an app through LaunchServices: when it can't, klug tells
/// LaunchServices about the app and resets again, which then works.
#[test]
fn fix_registers_an_app_that_tccutil_cannot_find_and_resets_again() {
    let f = fixture();
    executable(&pl_daemon(&f), "#!/bin/sh\n");
    f.fake
        .answer("pl", "running\npid 300\naccessibility NOT granted\n");
    f.fake.job("dev.test.pl", Some(300));
    *f.fake.reset.borrow_mut() = Some(Reset::Unchanged(
        "tccutil: No such bundle identifier \"dev.test.pl\"".to_string(),
    ));
    *f.fake.on_register.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        *st.reset.borrow_mut() = None;
    }));
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        if st.slept.get() >= 4 {
            st.answer("pl", "running\npid 300\naccessibility granted\n");
        }
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "pl"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("pl: dropped macOS's old Accessibility row for dev.test.pl (tccutil reset)"),
        "{out}"
    );
    assert!(out.contains("allow Pl when macOS asks"), "{out}");
    assert_eq!(f.fake.actions().len(), 5, "{:?}", f.fake.actions());
}

// ------------------------------------------------- Tatami: bare, then the app

/// A tenant shaped like Tatami 1.10.0: the daemon is an app's executable,
/// and the bare binary of the layout before is `old_daemon`.
const TM: &str = r#"[klug]
app_dirs = ["~/Applications"]

[tenant.tm]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/tm", "~/bin/tmd"]
version = ["~/bin/tm", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["dev.test.tm"]
privacy = ["accessibility"]
privacy_id = "dev.test.tm"
privacy_ask = ["~/bin/tm", "ping"]
daemon = "$APP_DIR/Tm.app/Contents/MacOS/tmd"
old_daemon = "~/bin/tmd"
apps = ["$APP_DIR/Tm.app"]
"#;

const TM_GRANTED: &str = "pong: tmd 1.10.0, Accessibility granted, 3 windows on 2 workspaces";
const TM_NOT: &str = "pong: tmd 1.10.0, Accessibility NOT granted (System Settings → Privacy & Security → Accessibility → tmd), 0 windows on 1 workspaces";

fn tm_fixture() -> Fixture {
    let mut f = Fixture::with(TM, &[("tm", "1.0.0")]);
    f.set_env(
        "APP_DIR",
        &f.home().join("Applications").display().to_string(),
    );
    f
}

fn tm_app_exe(f: &Fixture) -> PathBuf {
    f.home().join("Applications/Tm.app/Contents/MacOS/tmd")
}

/// The layout before: a bare ~/bin/tmd, run by launchd.
fn tm_bare(f: &Fixture, answer: &str) {
    let bare = f.home().join("bin/tmd");
    executable(&bare, "#!/bin/sh\n");
    f.fake.answer("tm", answer);
    f.fake.job("dev.test.tm", Some(100));
    f.fake.procs(&[(100, &bare)]);
}

/// The installer's first install of the app: the bare binary kept as
/// ~/bin/.tmd.prev, ~/bin/tmd a link into the app, launchd running the
/// app's executable.
fn tm_app(f: &Fixture, answer: &str) {
    let exe = tm_app_exe(f);
    executable(&exe, "#!/bin/sh\n");
    let bin = f.home().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if bin.join("tmd").exists() {
        std::fs::rename(bin.join("tmd"), bin.join(".tmd.prev")).unwrap();
    }
    std::os::unix::fs::symlink(&exe, bin.join("tmd")).unwrap();
    f.fake.answer("tm", answer);
    f.fake.job("dev.test.tm", Some(200));
    f.fake.procs(&[(200, &exe)]);
}

#[test]
fn status_checks_the_bare_binary_before_the_app_and_the_app_after() {
    let f = tm_fixture();
    tm_bare(&f, TM_GRANTED);
    let r = &json(&f)[0];
    assert_eq!(r["daemon"], "~/bin/tmd", "{r}");
    assert_eq!(r["state"], "trusted");
    assert_eq!(r["launchd"], true);
    assert_eq!(r["pid"], 100);

    tm_app(&f, TM_NOT);
    let r = &json(&f)[0];
    assert_eq!(
        r["daemon"], "~/Applications/Tm.app/Contents/MacOS/tmd",
        "{r}"
    );
    assert_eq!(r["state"], "untrusted");
    assert_eq!(r["launchd"], true);
    assert_eq!(r["pid"], 200);
    // Until the agent is reloaded launchd may still run the old path (a
    // link into the app now): still this product's daemon, under launchd.
    f.fake.procs(&[(200, &f.home().join("bin/tmd"))]);
    assert_eq!(json(&f)[0]["launchd"], true);
    assert!(f.fake.actions().is_empty(), "status only reads");
}

/// The first update to the app, the grant made at once (macOS kept it): no
/// click, and the note on the old entry, once.
#[test]
fn first_upgrade_granted_the_first_time_says_the_old_entry_once() {
    let f = tm_fixture();
    tm_bare(&f, TM_GRANTED);
    tm_app(&f, TM_GRANTED);
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix"]);
    assert_eq!(code, 0, "{out}");
    let note = "tm: System Settings may also list `tmd`: that is ~/bin/tmd from before Tm was an app. It is no longer used and harmless (even switched on); select it and press − to tidy up. (Said once.)";
    assert!(out.contains(note), "{out}");
    assert!(out.ends_with("tm: Accessibility granted\n"), "{out}");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    let (_, out) = f.klug(&["privacy", "fix"]);
    assert!(!out.contains("may also list"), "said twice: {out}");
}

/// The work Mac (2026-12-02): switched on in the list, but the running
/// daemon keeps saying NOT granted until it is restarted. The person
/// presses Enter; klug restarts it through launchd and the new one is
/// granted, confirmed by its own answer.
#[test]
fn not_granted_until_a_restart_after_the_switch() {
    let f = tm_fixture();
    tm_bare(&f, TM_GRANTED);
    tm_app(&f, TM_NOT);
    let kicks = Rc::new(std::cell::Cell::new(0));
    let k = kicks.clone();
    let exe = tm_app_exe(&f);
    *f.fake.on_kick.borrow_mut() = Some(Rc::new(move |st: &FakeState| {
        k.set(k.get() + 1);
        st.job("dev.test.tm", Some(300 + k.get()));
        st.procs(&[(300 + k.get(), &exe)]);
        // Only a daemon started after the switch (at 20 s) sees it.
        if st.slept.get() >= 20 {
            st.answer("tm", TM_GRANTED);
        }
    }));
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        if st.slept.get() == 24 {
            st.enter.set(true);
        }
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tm"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tm",
            "kickstart dev.test.tm",
            "open accessibility",
            "kickstart dev.test.tm",
        ]
    );
    assert_eq!(kicks.get(), 2);
    assert_eq!(f.fake.slept.get(), 24);
    assert!(
        out.contains("tm: allow Tm when macOS asks, or switch Tm on in System Settings → Privacy & Security → Accessibility (opened for you)"),
        "{out}"
    );
    assert!(out.contains("Press Enter once Tm is switched on"), "{out}");
    assert!(out.contains("System Settings may also list `tmd`"), "{out}");
    assert!(
        out.ends_with(&format!(
            "  `tm ping`: {TM_GRANTED}\ntm: Accessibility granted\n"
        )),
        "{out}"
    );
}

/// Never granted: the wait ends after 3 minutes with one last restart
/// through launchd, a countdown on the way, and the line saying what to do.
#[test]
fn not_granted_in_time_restarts_once_and_gives_up() {
    let f = tm_fixture();
    tm_app(&f, TM_NOT);
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tm"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(f.fake.slept.get(), 180);
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tm",
            "kickstart dev.test.tm",
            "open accessibility",
            "kickstart dev.test.tm",
        ]
    );
    assert_eq!(
        out.matches(" left: `tm ping` says NOT trusted").count(),
        5,
        "{out}"
    );
    assert!(
        out.contains("tm: still NOT granted after 3 minutes: allow Tm when macOS asks, or switch Tm on in System Settings → Privacy & Security → Accessibility; then `klug privacy fix tm` again"),
        "{out}"
    );
    // No old bare binary kept aside (a fresh install of the app): no note.
    assert!(!out.contains("may also list"), "{out}");
}

/// Ctrl+C during the wait is safe: by the time klug waits, everything it
/// does is done (the reset, the restart under launchd, Settings) and the
/// daemon runs under launchd; the wait itself only asks. Checked at every
/// tick of the wait.
#[test]
fn the_wait_only_asks_so_ctrl_c_is_safe() {
    let f = tm_fixture();
    tm_app(&f, TM_NOT);
    let seen = Rc::new(std::cell::Cell::new(0));
    let s = seen.clone();
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(move |st: &FakeState| {
        s.set(s.get() + 1);
        assert_eq!(
            st.actions(),
            [
                "tccutil reset Accessibility dev.test.tm",
                "kickstart dev.test.tm",
                "open accessibility"
            ]
        );
        assert!(st.jobs.borrow()["dev.test.tm"].running);
        if st.slept.get() >= 8 {
            st.answer("tm", TM_GRANTED);
        }
    }));
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix", "tm"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(seen.get(), 4);
    assert!(
        out.contains("Ctrl+C is safe: Tm keeps running under launchd and notices the switch by itself; `klug privacy fix tm` checks again."),
        "{out}"
    );
}

/// `klug doctor --login` and `klug status` on both layouts.
#[test]
fn doctor_and_status_know_both_layouts() {
    let f = tm_fixture();
    f.ok(&["install", "tm"]);
    tm_bare(&f, TM_NOT);
    let (code, out) = f.klug(&["doctor"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("tm: Accessibility NOT granted; fix: klug privacy fix tm"),
        "{out}"
    );
    tm_app(&f, TM_GRANTED);
    let (_, out) = f.klug(&["doctor"]);
    assert!(!out.contains("tm: Accessibility"), "{out}");
    // `klug status` reads the version through the link into the app.
    executable(
        &tm_app_exe(&f).with_file_name("tm"),
        "#!/bin/sh\necho \"tm 1.0.0\"\n",
    );
    std::fs::remove_file(f.home().join("bin/tm")).unwrap();
    std::os::unix::fs::symlink(tm_app_exe(&f).with_file_name("tm"), f.home().join("bin/tm"))
        .unwrap();
    let rows = f.status();
    assert_eq!(rows[0]["installed"], "1.0.0", "{rows:?}");
}

#[test]
fn fix_without_a_person_resets_nothing() {
    let f = fixture();
    tat_running(&f, NOT_GRANTED);
    let (code, out) = f.klug(&["privacy", "fix"]);
    assert_eq!(code, 1);
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert!(
        out.contains("run `klug privacy fix tat` at the terminal"),
        "{out}"
    );
    assert!(out.contains("pl: not installed; nothing to fix"), "{out}");
}

#[test]
fn fix_never_runs_under_klug_scratch() {
    let mut f = fixture();
    tat_running(&f, NOT_GRANTED);
    f.fake.job("dev.test.tat", None);
    f.set_env("KLUG_SCRATCH", "1");
    f.terminal(true);
    let (code, out) = f.klug(&["privacy", "fix"]);
    assert_eq!(code, 1);
    assert!(out.contains("KLUG_SCRATCH=1"), "{out}");
    let (code, out) = f.klug(&["privacy", "status"]);
    assert_eq!(code, 0);
    assert!(out.contains("KLUG_SCRATCH=1"), "{out}");
    assert_eq!(f.klug(&["privacy", "status", "--json"]).1.trim(), "[]");
    // And the end of an install says nothing and does nothing.
    let out = f.ok(&["install", "tat"]);
    assert!(!out.contains("privacy"), "{out}");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert_eq!(f.fake.slept.get(), 0);
}

#[test]
fn a_bare_or_empty_identifier_is_never_reset() {
    for bad in [
        "",
        " ",
        "Accessibility",
        "-a",
        "com",
        ".",
        "a.",
        "com.x y",
        "com.x;rm",
    ] {
        assert!(tcc_reset_args("Accessibility", bad).is_err(), "{bad:?}");
    }
    assert!(tcc_reset_args("All", "dev.test.tat").is_err());
    assert_eq!(
        tcc_reset_args("Accessibility", "com.vgupta.tatami").unwrap(),
        ["reset", "Accessibility", "com.vgupta.tatami"]
    );
    // klug.toml can't name one either.
    let f = fixture();
    f.manifest(&MANIFEST.replace("privacy_id = \"dev.test.tat\"", "privacy_id = \"\""));
    let (code, out) = f.klug(&["privacy", "status"]);
    assert_eq!(code, 2);
    assert!(out.contains("privacy_id"), "{out}");
}

#[test]
fn fix_refuses_a_tenant_that_needs_no_grant() {
    let f = Fixture::new();
    let (code, out) = f.klug(&["privacy", "fix", "a"]);
    assert_eq!(code, 2);
    assert!(out.contains("a needs no privacy grant"), "{out}");
    // A manifest with no privacy tenant: nothing to check, nothing said by
    // an install.
    let out = f.ok(&["install", "a"]);
    assert!(!out.contains("privacy"), "{out}");
}

// ------------------------------------------------- update, install, migrate

#[test]
fn update_with_all_trusted_prints_one_line_and_asks_nothing() {
    let f = fixture();
    tat_running(&f, GRANTED);
    let out = f.ok(&["install", "tat"]);
    // The privacy line is the last before install's ending (0.8.0).
    assert!(
        out.contains(
            "privacy: Accessibility granted: tat\n\n== klug install: the end\n  tat      ok "
        ),
        "{out}"
    );
    assert!(out.ends_with("next: nothing more to do\n"), "{out}");
    write(&f.product("tat").join("README"), "new\n");
    f.commit("change tat");
    f.terminal(true);
    f.answer(&["untouched"]);
    let out = f.ok(&["update"]);
    assert_eq!(out.matches("privacy:").count(), 1, "{out}");
    assert!(out.contains("privacy: Accessibility granted: tat"), "{out}");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert_eq!(
        f.answers.0.borrow().front().map(String::as_str),
        Some("untouched")
    );
}

#[test]
fn update_with_an_untrusted_tenant_runs_fix() {
    let f = fixture();
    tat_running(&f, GRANTED);
    f.ok(&["install", "tat"]);
    write(&f.product("tat").join("README"), "new\n");
    f.commit("change tat");
    // The new build lost the grant; the person allows it after 4 s.
    f.fake.answer("tat", NOT_GRANTED);
    *f.fake.on_sleep.borrow_mut() = Some(Rc::new(|st: &FakeState| {
        if st.slept.get() >= 4 {
            st.answer("tat", GRANTED);
        }
    }));
    f.terminal(true);
    let out = f.ok(&["update"]);
    assert!(
        out.contains("privacy: tat NOT trusted; fixing now"),
        "{out}"
    );
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tat",
            "kickstart dev.test.tat",
            "open accessibility"
        ]
    );
    // The fix ends the install phase; update's status and verify follow.
    assert!(
        out.contains("tat: Accessibility granted\n== 4. status\n"),
        "{out}"
    );
}

#[test]
fn an_untrusted_product_left_at_the_end_is_in_the_ending() {
    // No person: the click can't happen, so the ending says who needs it
    // and its next line is the command that walks through it.
    let f = fixture();
    tat_running(&f, NOT_GRANTED);
    let out = f.ok(&["install", "tat"]);
    let end = &out[out.find("== klug install: the end").expect(&out)..];
    assert!(end.contains("  tat      ok 1.0.0\n"), "{end}");
    assert!(
        end.contains("  needs you: tat: Accessibility is not granted; `./klug privacy fix tat` at a terminal says what to click\n"),
        "{end}"
    );
    assert!(end.ends_with("next: ./klug privacy fix tat\n"), "{end}");
}

#[test]
fn an_install_whose_product_cannot_say_resets_nothing() {
    // The home Mac today: Pluck 3.37.0 answers without a grant line. klug
    // says so and leaves TCC alone rather than resetting on a guess.
    let f = fixture();
    tat_running(&f, "pong: tatd 1.0.0, 2 windows on 1 workspaces");
    f.terminal(true);
    let out = f.ok(&["install", "tat"]);
    assert!(
        out.contains("privacy: tat: can't tell whether Accessibility is granted")
            && out.contains("nothing reset"),
        "{out}"
    );
    assert!(!out.contains("fixing now"), "{out}");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert_eq!(f.fake.slept.get(), 0);
}

#[test]
fn install_ends_by_restarting_a_daemon_a_terminal_started() {
    let f = fixture();
    tat_running(&f, GRANTED);
    f.fake.job("dev.test.tat", None);
    f.fake.procs(&[(200, &tatd(&f))]);
    let path = tatd(&f);
    *f.fake.on_kick.borrow_mut() = Some(Rc::new(move |st: &FakeState| {
        st.job("dev.test.tat", Some(201));
        st.procs(&[(201, &path)]);
    }));
    // No person: the launchd restart still happens, it needs no click.
    let out = f.ok(&["install", "tat"]);
    assert!(
        out.contains("privacy: tat outside launchd; fixing now"),
        "{out}"
    );
    assert_eq!(f.fake.actions(), ["kickstart dev.test.tat"]);
    assert!(
        out.contains("tat: Accessibility granted\n\n== klug install: the end\n"),
        "{out}"
    );
    assert!(!out.contains("needs you"), "{out}");
}

/// Ply from 3.20.0 on macOS: Plyterm.app holds plyd. The grant note is said
/// once per Mac; a plyd started before (no marker, or another pid's) is
/// named with what makes its panes Plyterm's; one the window started
/// responsible for itself is said to run as Plyterm. Before the app (the
/// script Plyterm.app of 3.19), nothing is said.
#[test]
fn ply_says_once_what_to_grant_and_which_plyd_asks_as_plyterm() {
    let manifest = r#"[klug]
order = ["ply"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v3.20.0"
binaries = ["~/bin/ply", "~/bin/plyd"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
sockets = ["~/plyrun/sock"]
apps = ["$APP_DIR/Plyterm.app"]
"#;
    let mut f = Fixture::with(manifest, &[("ply", "3.20.0")]);
    f.set_env(
        "APP_DIR",
        &f.home().join("Applications").display().to_string(),
    );
    let macos = f.home().join("Applications/Plyterm.app/Contents/MacOS");
    let bin_plyd = f.home().join("bin/plyd");
    // The script app of before: nothing to say.
    executable(&macos.join("ply"), "#!/bin/sh\nexec ~/bin/ply \"$@\"\n");
    f.fake.procs(&[(737, &bin_plyd)]);
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(!out.contains("privacy: ply"), "{out}");

    // The app: plyd inside it. The running one predates it.
    executable(&macos.join("plyd"), "#!/bin/sh\n");
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(
        out.contains("privacy: ply: Ply is the app Plyterm now"),
        "{out}"
    );
    assert!(
        out.contains("tccutil reset All com.dhishumb.plyterm"),
        "{out}"
    );
    assert!(
        out.contains("privacy: ply: plyd (pid 737) was started before Ply was the app Plyterm"),
        "{out}"
    );
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(
        !out.contains("Ply is the app Plyterm now"),
        "said twice: {out}"
    );
    assert!(out.contains("plyd (pid 737) was started before"), "{out}");

    // A marker for another pid, or one that couldn't disclaim, is no proof.
    write(
        &f.home().join("plyrun/plyd.started"),
        "pid 900\nresponsible self\n",
    );
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(out.contains("plyd (pid 737) was started before"), "{out}");
    write(
        &f.home().join("plyrun/plyd.started"),
        "pid 737\nresponsible inherited\n",
    );
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(out.contains("plyd (pid 737) was started before"), "{out}");

    // Restarted: the window started it responsible for itself.
    let app_plyd = macos.join("plyd");
    f.fake.procs(&[(900, &app_plyd)]);
    write(
        &f.home().join("plyrun/plyd.started"),
        "pid 900\nresponsible self\n",
    );
    let (_, out) = f.klug(&["privacy", "status"]);
    assert!(
        out.contains("privacy: ply: plyd (pid 900) runs as Plyterm"),
        "{out}"
    );
    assert!(!out.contains("started before"), "{out}");
}
