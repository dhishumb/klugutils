//! Earwig in klug (docs/plans/earwig-onboarding.md): selected only where
//! named, its capture mode in status and doctor, its `system` paths in the
//! snapshot, and `klug admin earwig` against a fake earwig and a fake sudo.
//! Nothing here runs the real sudo or the real earwig: the fixture's
//! context is isolated, `KLUG_SUDO` names a script that records its call
//! and runs the script it is given, and the fake earwig answers from files
//! in the scratch HOME.

mod common;

use std::path::{Path, PathBuf};

use common::*;

/// Tenant `b` stands for the seven (selected by default, no Keychain item,
/// so no password question); `earwig` as klug.toml has it, with its
/// binary in the scratch HOME and system paths under a /Library folder
/// nothing creates.
const MANIFEST: &str = r#"[klug]
order = ["b", "earwig"]
app_dirs = ["~/Applications"]

[tenant.b]
upstream = "none"
tag = "v2.0.0"
binaries = ["~/bin/b"]
version = ["~/bin/b", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]

[tenant.earwig]
upstream = "none"
tag = "v0.2.0"
binaries = ["~/bin/earwig"]
version = ["~/bin/earwig", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
config = ["$KLUG_HOME/data/earwig"]
system = ["/Library/klug-test-never-there/local.earwig.ChmodBPF.plist"]
platforms = ["macos"]
default_selected = false
"#;

/// The fixture's installer, except that earwig's binary is the fake below.
const INSTALLER: &str = r#"#!/bin/sh
set -e
name=$(basename "$(pwd)")
v=$(cat VERSION)
echo "fake installer: $name $v $*"
mkdir -p target/release "$HOME/bin"
echo built > "target/release/$name"
if [ "$name" = earwig ]; then
    cp "$HOME/fake-earwig" "$HOME/bin/earwig"
else
    printf '#!/bin/sh\necho "%s %s"\n' "$name" "$v" > "$HOME/bin/$name"
fi
chmod +x "$HOME/bin/$name"
echo "$*" >> "$HOME/ran-$name"
"#;

/// A fake earwig: logs every call; `install --status` reads
/// ~/earwig-status.json; the dry runs print a script that leaves a mark.
const FAKE_EARWIG: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/earwig-calls"
case "$1 $2" in
    "--version "*) echo "earwig 0.2.0" ;;
    "install --status") cat "$HOME/earwig-status.json" ;;
    "install --dry-run") printf '#!/bin/sh\n# fake install script\necho install >> "$HOME/admin-ran"\n' ;;
    "uninstall --dry-run") printf '#!/bin/sh\n# fake uninstall script\necho uninstall >> "$HOME/admin-ran"\n' ;;
    *) echo "fake earwig: unexpected $*" >&2; exit 9 ;;
esac
"#;

/// A fake sudo: records its arguments and runs them (no privilege).
const FAKE_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
exec "$@"
"#;

fn fixture() -> Fixture {
    let mut f =
        Fixture::with_installer(MANIFEST, &[("b", "2.0.0"), ("earwig", "0.2.0")], INSTALLER);
    executable(&f.home().join("fake-earwig"), FAKE_EARWIG);
    let sudo = f.root.join("fake-sudo");
    executable(&sudo, FAKE_SUDO);
    f.set_env(klug::admin::SUDO_ENV, sudo.to_str().unwrap());
    status_is(&f, "not_installed", false, false);
    f
}

fn status_is(f: &Fixture, state: &str, installed: bool, current: bool) {
    write(
        &f.home().join("earwig-status.json"),
        &serde_json::json!({
            "schema": 1,
            "install": {
                "state": state,
                "summary": "partly installed; missing: the boot script",
                "facts": {"boot_script_installed": installed, "boot_script_current": current},
            },
        })
        .to_string(),
    );
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn calls(f: &Fixture) -> Vec<String> {
    read(&f.home().join("earwig-calls"))
        .lines()
        .map(str::to_string)
        .collect()
}

fn sudo_calls(f: &Fixture) -> String {
    read(&f.home().join("sudo-calls"))
}

fn admin_ran(f: &Fixture) -> String {
    read(&f.home().join("admin-ran"))
}

fn tmp_files(f: &Fixture) -> Vec<PathBuf> {
    std::fs::read_dir(f.ctx.klug_home.join("tmp"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- selection

#[test]
fn earwig_is_installed_only_where_named() {
    let f = fixture();
    // A machine that never chose: b is selected, earwig is not.
    let rows = f.status();
    let row = |t: &str| rows.iter().find(|r| r["tenant"] == t).unwrap().clone();
    assert_eq!(row("b")["selected"], true);
    assert_eq!(row("earwig")["selected"], false);
    assert_eq!(f.planned(&[]), ["b"]);

    // A machine set up with the others, then updated: earwig is left
    // alone (not installed, not looked at).
    let out = f.ok(&["setup", "b", "--no-pull"]);
    assert!(f.ran("b"), "{out}");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!f.ran("earwig"), "{out}");
    assert!(!out.contains("earwig"), "{out}");
    // `klug install` with no names installs what is selected: not earwig.
    let out = f.ok(&["install"]);
    assert!(!f.ran("earwig"), "{out}");
    assert!(calls(&f).is_empty());
    let check = f.klug(&["check"]).1;
    assert!(!check.contains("earwig"), "{check}");

    // Named: selected and installed, and the others are untouched.
    let before_b = read(&f.home().join("ran-b"));
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert!(f.ran("earwig"), "{out}");
    assert_eq!(read(&f.home().join("ran-b")), before_b);
    assert_eq!(f.state("earwig").0, "ok");
    assert!(f.ok(&["check"]).contains("earwig"));
    // Deselected: an update leaves it alone again.
    f.ok(&["deselect", "earwig"]);
    assert_eq!(f.planned(&[]), Vec::<String>::new());
}

#[test]
fn a_new_machine_is_offered_earwig_only_by_name() {
    let f = fixture();
    // Enter: the defaults for this platform, which do not include earwig.
    f.answer(&[""]);
    let out = f.ok(&["install"]);
    assert!(out.contains("For macos: b\n"), "{out}");
    assert!(out.contains("also, only when named: earwig"), "{out}");
    assert!(f.ran("b") && !f.ran("earwig"), "{out}");
}

#[test]
fn earwig_is_not_for_linux() {
    let mut f = fixture();
    f.ctx.os = "linux".to_string();
    let (code, out) = f.klug(&["select", "earwig"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("earwig is not for linux"), "{out}");
}

// ---------------------------------------------------------------- the mode line

#[test]
fn status_and_doctor_name_the_capture_mode_and_update_never_asks_for_admin() {
    let f = fixture();
    // Not installed: no line, nothing asked.
    assert!(!f.ok(&["status"]).contains("capture"));
    assert!(calls(&f).is_empty());

    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    // The end of the first update with capture off says so, once.
    assert!(
        out.contains("packet capture is off (reduced mode); `./klug admin earwig`"),
        "{out}"
    );
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("packet capture is off"), "{out}");

    let text = f.ok(&["status"]);
    assert!(
        text.contains("earwig: capture off (reduced mode): `./klug admin earwig` sets it up"),
        "{text}"
    );
    let rows = f.status();
    let row = rows.iter().find(|r| r["tenant"] == "earwig").unwrap();
    assert_eq!(row["capture"], "off");
    assert!(
        rows.iter()
            .all(|r| r["tenant"] == "earwig" || r.get("capture").is_none())
    );

    // Doctor: off is a note, never a problem (no notification at login).
    let (code, out) = f.klug(&["doctor"]);
    assert!(out.contains("note: earwig: capture off"), "{out}");
    assert!(
        !out.contains("earwig: capture off (reduced mode); fix"),
        "{out}"
    );
    let _ = code;
    // Set up but partly: a problem, with the fix.
    status_is(&f, "partial", true, true);
    let (_, out) = f.klug(&["doctor"]);
    assert!(out.contains("earwig: capture partly set up"), "{out}");
    assert!(out.contains("fix: ./klug admin earwig"), "{out}");
    // Older boot script.
    status_is(&f, "ready", true, false);
    assert!(
        f.ok(&["status"])
            .contains("capture set up by an older Earwig")
    );
    status_is(&f, "needs_relogin", true, true);
    assert!(f.ok(&["status"]).contains("log out and back in"));
    status_is(&f, "ready", true, true);
    assert!(f.ok(&["status"]).contains("earwig: capture on"));

    // Through all of it: earwig was asked its version and its status, and
    // nothing else; sudo was never run.
    for c in calls(&f) {
        assert!(
            c == "--version" || c == "install --status --json",
            "unexpected earwig call: {c}"
        );
    }
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(admin_ran(&f), "");
}

#[test]
fn a_hung_earwig_never_holds_status_up_for_long() {
    let f = fixture();
    f.ok(&["setup", "earwig", "--no-pull"]);
    // Replace the installed fake with one whose status never answers.
    executable(
        &f.home().join("bin/earwig"),
        "#!/bin/sh\ncase \"$1\" in --version) echo earwig 0.2.0 ;; *) exec sleep 600 ;; esac\n",
    );
    let t = std::time::Instant::now();
    let text = f.ok(&["status"]);
    assert!(t.elapsed() < std::time::Duration::from_secs(30));
    assert!(
        text.contains("capture: cannot tell (no answer within 10s)"),
        "{text}"
    );
}

// ---------------------------------------------------------------- snapshot

#[test]
fn snapshot_records_earwigs_system_paths_by_existence_only() {
    let f = fixture();
    f.ok(&["snapshot", "s0"]);
    let snap = read(&f.ctx.klug_home.join("snapshots/s0.json"));
    // Not selected: not in the surface.
    assert!(!snap.contains("ChmodBPF"), "{snap}");
    f.ok(&["setup", "earwig", "--no-pull"]);
    f.ok(&["snapshot", "s1"]);
    let snap: serde_json::Value =
        serde_json::from_str(&read(&f.ctx.klug_home.join("snapshots/s1.json"))).unwrap();
    let sys: Vec<&serde_json::Value> = snap["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "system")
        .collect();
    assert_eq!(sys.len(), 1, "{snap}");
    assert_eq!(sys[0]["tenant"], "earwig");
    assert_eq!(sys[0]["exists"], false);
    assert_eq!(
        sys[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["exists", "kind", "path", "tenant"]
    );
    let (code, out) = f.klug(&["verify", "s1"]);
    assert_eq!(code, 0, "{out}");
}

// ---------------------------------------------------------------- klug admin

#[test]
fn admin_shows_the_script_and_runs_nothing_when_declined() {
    let f = fixture();
    f.ok(&["setup", "earwig", "--no-pull"]);
    f.terminal(true);
    f.answer(&["n"]);
    let out = f.ok(&["admin", "earwig"]);
    assert!(out.contains("earwig: capture off"), "{out}");
    assert!(out.contains("# fake install script"), "{out}");
    assert!(
        out.contains("/Library/klug-test-never-there/local.earwig.ChmodBPF.plist"),
        "{out}"
    );
    assert!(out.contains("Run it now with sudo? [y/N]"), "{out}");
    assert!(out.contains("nothing run"), "{out}");
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(admin_ran(&f), "");
    // Enter alone is no too.
    f.answer(&[""]);
    f.ok(&["admin", "earwig"]);
    assert_eq!(sudo_calls(&f), "");
}

#[test]
fn admin_runs_exactly_the_script_shown_through_sudo_on_yes() {
    let f = fixture();
    f.ok(&["setup", "earwig", "--no-pull"]);
    f.terminal(true);
    f.answer(&["y"]);
    let out = f.ok(&["admin", "earwig"]);
    let sudo = sudo_calls(&f);
    assert!(sudo.starts_with("/bin/sh "), "{sudo}");
    assert!(sudo.contains("/tmp/earwig-admin-"), "{sudo}");
    assert_eq!(admin_ran(&f), "install\n", "{out}");
    // The script file is gone again.
    assert!(tmp_files(&f).is_empty(), "{:?}", tmp_files(&f));
    // It asked the status before and after.
    let asked = calls(&f)
        .iter()
        .filter(|c| *c == "install --status --json")
        .count();
    assert!(asked >= 2, "{:?}", calls(&f));
}

#[test]
fn admin_needs_a_terminal_and_dry_run_runs_nothing() {
    let f = fixture();
    f.ok(&["setup", "earwig", "--no-pull"]);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["admin", "earwig"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("this is not one; nothing run"), "{out}");
    f.terminal(true);
    f.answer(&["y"]);
    let out = f.ok(&["admin", "earwig", "--dry-run"]);
    assert!(out.contains("# fake install script") && out.contains("--dry-run; nothing run"));
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(admin_ran(&f), "");
}

#[test]
fn admin_undo_runs_the_uninstall_script_and_on_does_nothing() {
    let f = fixture();
    f.ok(&["setup", "earwig", "--no-pull"]);
    f.terminal(true);
    // Off and nothing under /Library: nothing to undo.
    let out = f.ok(&["admin", "earwig", "--undo"]);
    assert!(out.contains("nothing to undo"), "{out}");
    status_is(&f, "ready", true, true);
    let out = f.ok(&["admin", "earwig"]);
    assert!(
        out.contains("capture on") && out.contains("nothing to do"),
        "{out}"
    );
    f.answer(&["y"]);
    let out = f.ok(&["admin", "earwig", "--undo"]);
    assert!(out.contains("# fake uninstall script"), "{out}");
    assert!(out.contains("earwig uninstall --shell-only"), "{out}");
    assert_eq!(admin_ran(&f), "uninstall\n");
}

#[test]
fn admin_refuses_other_products_and_a_missing_earwig() {
    let f = fixture();
    let (code, out) = f.klug(&["admin", "b"]);
    assert_eq!(code, 2);
    assert!(out.contains("b has no administrator step"), "{out}");
    let (code, out) = f.klug(&["admin", "earwig"]);
    assert_eq!(code, 1);
    assert!(out.contains("`./klug setup earwig` installs it"), "{out}");
    let (code, _) = f.klug(&["admin"]);
    assert_eq!(code, 2);
    // A script earwig gives that is not one is never run.
    f.ok(&["setup", "earwig", "--no-pull"]);
    executable(
        &f.home().join("bin/earwig"),
        "#!/bin/sh\ncase \"$1 $2\" in \"--version \"*) echo earwig 0.2.0 ;; \"install --status\") cat \"$HOME/earwig-status.json\" ;; *) echo 'rm -rf /' ;; esac\n",
    );
    f.terminal(true);
    f.answer(&["y"]);
    let (code, out) = f.klug(&["admin", "earwig"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("gave no script"), "{out}");
    assert_eq!(sudo_calls(&f), "");
}

#[test]
fn a_real_run_never_takes_sudo_from_the_environment() {
    // The seam is for isolated (test) and scratch contexts only.
    let mut f = fixture();
    f.ctx.isolated = false;
    executable(&f.home().join("bin/earwig"), FAKE_EARWIG);
    // With the real /usr/bin/sudo the script would run as root: decline.
    f.terminal(true);
    f.answer(&["n"]);
    let out = f.ok(&["admin", "earwig"]);
    assert!(out.contains("nothing run"), "{out}");
    assert_eq!(sudo_calls(&f), "");
}
