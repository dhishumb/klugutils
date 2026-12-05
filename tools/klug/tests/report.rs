//! `klug report`: one screenful, read-only, on a fake macOS and a fake
//! Linux machine. Every question goes to the fake probe; the test checks
//! it asked nothing that could prompt or start a daemon.

mod common;

use std::path::Path;

use common::*;

const MANIFEST: &str = r#"[klug]
order = ["ply", "kludge", "issei", "tatami", "ermine"]
app_dirs = ["~/Applications"]

[tenant.ply]
upstream = "none"
tag = "v3.16.2"
binaries = ["~/bin/ply"]
version = ["~/bin/ply", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]

[tenant.kludge]
upstream = "none"
tag = "v8.10.2"
binaries = ["~/bin/kludge"]
version = ["~/bin/kludge", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]

[tenant.issei]
upstream = "none"
tag = "v3.4.1"
binaries = ["~/bin/issei"]
version = ["~/bin/issei", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]

[tenant.tatami]
upstream = "none"
tag = "v1.7.1"
binaries = ["~/bin/tatami"]
version = ["~/bin/tatami", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
agents = ["dev.test.tatami"]
privacy = ["accessibility"]
privacy_id = "dev.test.tatami"
privacy_ask = ["~/bin/tatami", "ping"]
daemon = "~/bin/tatamid"

[tenant.ermine]
upstream = "none"
tag = "v3.7.2"
binaries = ["~/bin/ermine"]
version = ["~/bin/ermine", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
"#;

const PRODUCTS: [(&str, &str); 5] = [
    ("ply", "3.16.2"),
    ("kludge", "8.10.2"),
    ("issei", "3.4.1"),
    ("tatami", "1.7.1"),
    ("ermine", "3.7.2"),
];

/// Four products installed by klug (Issei left out), Kludge failing its
/// upgrade on the last run.
fn machine() -> Fixture {
    let f = Fixture::with(MANIFEST, &PRODUCTS);
    let h = f.home().to_path_buf();
    *f.fake.os_version.borrow_mut() = Some("macOS 15.1 (24B83)".to_string());
    f.ok(&["deselect", "issei"]);
    f.ok(&["install", "ply", "kludge", "tatami", "ermine"]);
    // Ply still in its old folder (installed before the new layout),
    // Kludge in the new one.
    std::fs::rename(f.ctx.klug_home.join("data/ply"), h.join(".ply")).unwrap();
    write(&h.join(".ply/config.toml"), "ply = 1\n");
    write(&f.ctx.klug_home.join("data/kludge/kludge.db"), "x\n");
    // A new commit for Kludge, and its installer fails.
    write(&f.product("kludge").join("README"), "new\n");
    f.commit("change kludge");
    f
}

fn plyd(f: &Fixture) -> std::path::PathBuf {
    f.home().join("bin/plyd")
}

fn run_failing_kludge(f: &mut Fixture) {
    f.set_env("FAKE_FAIL", "kludge");
    let (code, _) = f.klug(&["install", "kludge"]);
    assert_eq!(code, 1);
    f.clear_env("FAKE_FAIL");
}

fn line_of<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines()
        .find(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("no line starting {start:?}:\n{text}"))
}

#[test]
fn macos_one_screenful_read_only() {
    let mut f = machine();
    run_failing_kludge(&mut f);
    let h = f.home().to_path_buf();
    executable(&h.join("bin/tatamid"), "#!/bin/sh\n");
    f.fake.job("dev.test.tatami", Some(301));
    f.fake.answer(
        "tatami",
        "pong: tatamid 1.7.1, Accessibility granted, 2 windows",
    );
    f.fake.answer(
        "kludge server status",
        "kludge server: running (pid 77, kludge 8.10.2, protocol v5)",
    );
    f.fake.answer(
        "ermine store status",
        "store: /h/.ermine/ermine.db (SQLCipher 4.6)\nkey: Keychain, service dev.dhishumb.ermine, account db-key: opens the store\n",
    );
    f.fake.procs(&[
        (500, &plyd(&f)),
        (77, &h.join("bin/kludge")),
        (301, &h.join("bin/tatamid")),
    ]);
    f.fake.ply_store.borrow_mut().insert(
        "status".to_string(),
        "state: open, 3 sessions (/h/.ply/state.db)\nkey: keychain, account db-key\n".to_string(),
    );
    *f.fake.signer.borrow_mut() = "klugutils-codesign".to_string();
    // Something secret-looking in klug's environment never shows.
    f.set_env("SOME_TOKEN", "hunter2-do-not-print");
    f.terminal(true);
    f.answer(&["untouched"]);

    let out = f.ok(&["report"]);
    assert!(out.starts_with("klug report  "), "{out}");
    assert!(
        line_of(
            &out,
            concat!("klug ", env!("CARGO_PKG_VERSION"), "  checkout ")
        )
        .contains("  main @ "),
        "{out}"
    );
    assert!(
        line_of(&out, concat!("klug ", env!("CARGO_PKG_VERSION"))).ends_with("(clean)"),
        "{out}"
    );
    assert_eq!(line_of(&out, "os: "), "os: macOS 15.1 (24B83)");
    // Ply: old folder, plyd running, signed, its store asked.
    assert_eq!(
        line_of(&out, "  ply "),
        "  ply      selected, installed 3.16.2, pin 3.16.2, state ok"
    );
    assert!(
        out.contains(
            "           data ~/.ply (old; moving it ended with klugutils tag last-migrate)  |  plyd running (pid 500"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "           signed klugutils-codesign  |  store open, 3 sessions (/h/.ply/state.db)\n"
        ),
        "{out}"
    );
    // Kludge: failed last run, new folder, its server by its own status.
    assert!(
        line_of(&out, "  kludge ").contains("installed 8.10.2, pin 8.10.2, state failed"),
        "{out}"
    );
    assert!(
        out.contains("data ~/.klugutils/data/kludge (new)")
            || out.contains("/klughome/data/kludge (new)"),
        "{out}"
    );
    assert!(out.contains("server running (pid 77"), "{out}");
    // Tatami: its daemon and its grant.
    assert!(out.contains("tatamid running (pid 301"), "{out}");
    assert!(out.contains("privacy trusted"), "{out}");
    // Ermine: its own store status, headless.
    assert!(out.contains("store key opens the store"), "{out}");
    assert_eq!(
        line_of(&out, "  issei "),
        "  issei    not selected, not installed"
    );
    // The last run, what failed, its log's end and the ending.
    assert!(
        line_of(&out, "last run: ").contains("`install kludge`"),
        "{out}"
    );
    assert!(line_of(&out, "last run: ").ends_with("failed"), "{out}");
    assert!(
        out.contains("  kludge   8.10.2 -> 8.10.2  failed  log: "),
        "{out}"
    );
    assert!(out.contains("last 15 lines of kludge's log ("), "{out}");
    assert!(out.contains("  | failing on purpose"), "{out}");
    assert!(out.contains("its ending:\n"), "{out}");
    assert!(out.contains("  == klug install: the end"), "{out}");
    assert!(
        out.contains("    kludge   FAILED: its installer failed (log: "),
        "{out}"
    );
    // Read-only: nothing asked of the person, nothing done.
    assert!(!out.contains("hunter2"), "{out}");
    assert_eq!(f.fake.actions(), ["ply store status"]);
    assert_eq!(
        f.answers.0.borrow().front().map(String::as_str),
        Some("untouched")
    );
    // One screenful (a phone photo).
    assert!(
        out.lines().count() <= 60,
        "{} lines:\n{out}",
        out.lines().count()
    );

    // --file: the same text, and where it is.
    let file = f.root.join("report.txt");
    let out2 = f.ok(&["report", "--file", file.to_str().unwrap()]);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(out2.starts_with(&saved), "{out2}");
    assert!(
        out2.ends_with(&format!("written to {}\n", file.display())),
        "{out2}"
    );
}

#[test]
fn ply_is_asked_only_when_asking_is_harmless() {
    let f = machine();
    // No plyd: `ply store status` would start one.
    let out = f.ok(&["report"]);
    assert!(
        out.contains("store not asked (plyd isn't running; asking would start it)"),
        "{out}"
    );
    // A plyd older than the installed build: asking would make it switch
    // or restart.
    f.fake.procs(&[(500, &plyd(&f))]);
    write(&f.home().join("bin/.plyd.stale-pids"), "500\n");
    let out = f.ok(&["report"]);
    assert!(
        out.contains("store not asked (the running plyd is older than the installed build; asking would make it switch or restart)"),
        "{out}"
    );
    assert!(f.fake.actions().is_empty(), "{:?}", f.fake.actions());
    // A machine klug never ran on: no registry, still a report.
    let g = Fixture::with(MANIFEST, &PRODUCTS);
    let out = g.ok(&["report"]);
    assert!(out.contains("last run: none yet"), "{out}");
}

#[test]
fn linux_keyring_and_no_signing() {
    let mut f = machine();
    f.ctx.os = "linux".to_string();
    *f.fake.os_version.borrow_mut() = Some("Ubuntu 24.04.1 LTS".to_string());
    f.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus");
    *f.fake.collection.borrow_mut() = Some(klug::probe::Collection::Locked);
    // Linux's ps names only the program.
    f.fake.procs(&[(500, Path::new("plyd"))]);
    f.fake.ply_store.borrow_mut().insert(
        "status".to_string(),
        "state: open, 2 sessions (/h/.klugutils/data/ply/state.db)\n".to_string(),
    );
    f.fake.answer(
        "ermine store status",
        "key: Secret Service, service dev.dhishumb.ermine, account db-key: opens the store\n",
    );
    let out = f.ok(&["report"]);
    assert_eq!(line_of(&out, "os: "), "os: Ubuntu 24.04.1 LTS");
    assert!(out.contains("plyd running (pid 500)"), "{out}");
    assert!(out.contains("store open, 2 sessions"), "{out}");
    assert!(!out.contains("signed "), "{out}");
    assert!(!out.contains("privacy "), "{out}");
    // A locked keyring: never read (its dialog), and said as --check says it.
    assert!(
        out.contains(
            "store not asked (the login keyring is locked; reading it would bring up its dialog)"
        ),
        "{out}"
    );
    assert!(out.contains("keyring (klug keyring --check):\n"), "{out}");
    assert!(
        out.contains("  login keyring: the default collection is locked\n"),
        "{out}"
    );
    assert!(out.contains("  not ready: it is locked\n"), "{out}");
    assert_eq!(f.fake.actions(), ["ply store status"]);
}
