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
    // Nothing changed, so no restart: Settings, and the click by hand.
    assert_eq!(
        f.fake.actions(),
        [
            "tccutil reset Accessibility dev.test.tat",
            "open accessibility"
        ]
    );
    assert_eq!(f.fake.slept.get(), 180);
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

#[test]
fn fix_names_the_app_for_a_daemon_inside_one() {
    let f = fixture();
    executable(&pl_daemon(&f), "#!/bin/sh\n");
    f.fake
        .answer("pl", "running\npid 300\naccessibility NOT granted\n");
    f.fake.job("dev.test.pl", Some(300));
    *f.fake.reset.borrow_mut() = Some(Reset::Unchanged("no".to_string()));
    f.terminal(true);
    let (_, out) = f.klug(&["privacy", "fix", "pl"]);
    assert!(
        out.contains("remove Pl with −, then add ~/Applications/Pl.app with +"),
        "{out}"
    );
    assert!(
        f.fake
            .actions()
            .contains(&"tccutil reset Accessibility dev.test.pl".to_string())
    );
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
