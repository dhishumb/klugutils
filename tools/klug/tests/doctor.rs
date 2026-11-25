//! `klug doctor` against a fake probe (docs/plans/grant-once.md, design
//! 5): no notification is shown, no launchctl runs, ply is never asked.

mod common;

use std::path::PathBuf;

use common::*;

const MANIFEST: &str = r#"[klug]
order = ["ply", "tat", "svc"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/ply"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]

[tenant.tat]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/tat"]
version = ["~/bin/tat", "--version"]
install = ["scripts/install.sh"]
agents = ["dev.test.tat"]
privacy = ["accessibility"]
privacy_id = "dev.test.tat"
privacy_ask = ["~/bin/tat", "ping"]
daemon = "~/bin/tatd"
logs = ["~/tat.log"]

[tenant.svc]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/svc"]
version = ["~/bin/svc", "--version"]
install = ["scripts/install.sh"]
agents = ["dev.test.svc"]
logs = ["~/svc.log"]
"#;

/// 2026-11-25T04:09:42Z.
const BOOT: i64 = 1_795_579_782;

/// Everything well: tat trusted under launchd, svc's agent running, one
/// window per Ply session, no errors since boot.
fn well() -> Fixture {
    let f = Fixture::with(
        MANIFEST,
        &[("ply", "1.0.0"), ("tat", "1.0.0"), ("svc", "1.0.0")],
    );
    let tatd = f.home().join("bin/tatd");
    executable(&tatd, "#!/bin/sh\n");
    executable(&f.home().join("bin/ply"), "#!/bin/sh\n");
    f.fake
        .answer("tat", "pong: tatd, Accessibility granted, 1 windows");
    f.fake.job("dev.test.tat", Some(100));
    f.fake.procs(&[(100, &tatd)]);
    for l in ["dev.test.tat", "dev.test.svc"] {
        write(&plist(&f, l), "<plist/>\n");
    }
    f.fake.job("dev.test.svc", Some(101));
    *f.fake.ply.borrow_mut() = Some(vec![("claude-dev".into(), 1), ("editor".into(), 0)]);
    f.fake.boot.set(Some(BOOT));
    write(
        &f.home().join("tat.log"),
        "2026-11-25T04:00:00.1Z ERROR tatd: before the restart\n2026-11-25T04:31:02.7Z  INFO key tap installed\n",
    );
    f
}

fn plist(f: &Fixture, label: &str) -> PathBuf {
    f.home()
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist"))
}

fn login_log(f: &Fixture) -> String {
    std::fs::read_to_string(f.ctx.klug_home.join("logs/login.log")).unwrap_or_default()
}

fn notifications(f: &Fixture) -> Vec<String> {
    f.fake
        .actions()
        .into_iter()
        .filter(|a| a.starts_with("notify "))
        .collect()
}

#[test]
fn login_is_quiet_when_all_is_well() {
    let f = well();
    let (code, out) = f.klug(&["doctor", "--login"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "");
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    assert!(
        login_log(&f).trim_end().ends_with(" all well"),
        "{}",
        login_log(&f)
    );
    // Without --login it says so, and notifies nothing.
    let (code, out) = f.klug(&["doctor"]);
    assert_eq!(code, 0);
    assert_eq!(out, "klug doctor: all well\n");
}

#[test]
fn login_raises_one_notification_per_problem() {
    let f = well();
    f.fake.answer(
        "tat",
        "pong: tatd, Accessibility NOT granted (…), 0 windows",
    );
    *f.fake.ply.borrow_mut() = Some(vec![("claude-dev".into(), 2), ("editor".into(), 1)]);
    f.fake.job("dev.test.svc", None);
    write(
        &f.home().join("svc.log"),
        "2026-11-25T04:10:00.0Z ERROR svc: socket taken\n2026-11-25T04:11:00.0Z ERROR svc: socket taken again\n",
    );
    let (code, out) = f.klug(&["doctor", "--login"]);
    assert_eq!(code, 1, "{out}");
    let n = notifications(&f);
    assert_eq!(n.len(), 4, "{n:#?}");
    assert_eq!(
        n[0],
        "notify klug: tat: Accessibility NOT granted. Fix: klug privacy fix tat"
    );
    assert!(
        n[1].starts_with(
            "notify klug: svc: dev.test.svc is not running. Fix: launchctl kickstart gui/"
        ),
        "{n:#?}"
    );
    assert_eq!(
        n[2],
        "notify klug: ply: session claude-dev is open in 2 windows (the same shells in each). Fix: close all but one of its Plyterm windows"
    );
    assert!(n[3].starts_with("notify klug: svc: 2 errors in its log since boot; the last: 2026-11-25T04:11:00.0Z ERROR svc: socket taken again. Fix: read ~/svc.log"), "{n:#?}");
    // Each one is in login.log; nothing else was done.
    let log = login_log(&f);
    assert_eq!(log.lines().count(), 4, "{log}");
    assert!(
        log.contains("ply: session claude-dev is open in 2 windows"),
        "{log}"
    );
    assert_eq!(f.fake.actions().len(), 4);
}

#[test]
fn a_ply_session_with_two_windows_is_reported() {
    let f = well();
    *f.fake.ply.borrow_mut() = Some(vec![("claude-dev".into(), 2)]);
    let (code, out) = f.klug(&["doctor"]);
    assert_eq!(code, 1);
    assert_eq!(
        out,
        "ply: session claude-dev is open in 2 windows (the same shells in each); fix: close all but one of its Plyterm windows\n"
    );
    assert!(
        notifications(&f).is_empty(),
        "plain doctor notifies nothing"
    );
}

#[test]
fn a_daemon_outside_launchd_and_an_unloaded_agent_are_reported() {
    let f = well();
    f.fake.job("dev.test.tat", None);
    f.fake.jobs.borrow_mut().remove("dev.test.svc");
    let (code, out) = f.klug(&["doctor"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("tat: runs outside launchd, so macOS checks the grant of whatever started it; fix: klug privacy fix tat"),
        "{out}"
    );
    assert!(
        out.contains("svc: launchd has not loaded dev.test.svc; fix: launchctl bootstrap gui/"),
        "{out}"
    );
    // An agent whose plist isn't installed here is not this Mac's.
    std::fs::remove_file(plist(&f, "dev.test.svc")).unwrap();
    assert!(!f.klug(&["doctor"]).1.contains("svc"));
}

#[test]
fn login_waits_through_the_probe() {
    let f = well();
    assert_eq!(f.klug(&["doctor", "--login", "--after", "60"]).0, 0);
    assert_eq!(f.fake.slept.get(), 60);
    assert_eq!(f.klug(&["doctor", "--after"]).0, 2);
}

#[test]
fn the_agent_plist() {
    let mut f = well();
    let (code, text) = f.klug(&["doctor", "--agent-plist"]);
    assert_eq!(code, 0);
    assert!(text.contains("<string>dev.dhishumb.klug.login</string>"));
    let repo_klug = f.ctx.repo.join("klug").display().to_string();
    assert!(
        text.contains(&format!(
            "<string>/bin/sh</string>\n\t\t<string>{repo_klug}</string>\n\t\t<string>doctor</string>\n\t\t<string>--login</string>\n\t\t<string>--after</string>\n\t\t<string>60</string>"
        )),
        "{text}"
    );
    assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"));
    // The fixture's root is not ~/.klugutils, so the agent names it...
    assert!(text.contains("<key>KLUG_HOME</key>"), "{text}");
    // ...but for the real root it must not: KLUG_HOME set makes every
    // product treat its real folder as a scratch one.
    f.ctx.klug_home = f.home().join(".klugutils");
    let (_, text) = f.klug(&["doctor", "--agent-plist"]);
    assert!(!text.contains("KLUG_HOME"), "{text}");
    assert!(f.fake.actions().is_empty());
}

#[test]
fn installing_and_removing_the_agent_goes_through_launchd() {
    let mut f = well();
    let p = plist(&f, "dev.dhishumb.klug.login");
    let out = f.ok(&["doctor", "--install-agent"]);
    assert!(out.contains("runs 60 s after each login"), "{out}");
    assert!(p.is_file());
    assert_eq!(f.fake.actions(), [format!("load {}", p.display())]);
    f.fake.job("dev.dhishumb.klug.login", None);
    f.ok(&["doctor", "--remove-agent"]);
    assert!(!p.exists());
    assert_eq!(f.fake.actions()[1], "unload dev.dhishumb.klug.login");
    // Never under KLUG_SCRATCH=1.
    f.set_env("KLUG_SCRATCH", "1");
    let (code, out) = f.klug(&["doctor", "--install-agent"]);
    assert_eq!(code, 1);
    assert!(out.contains("KLUG_SCRATCH=1"), "{out}");
    assert!(!p.exists());
    assert_eq!(f.fake.actions().len(), 2);
}
