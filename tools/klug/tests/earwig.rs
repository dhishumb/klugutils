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
/// ~/earwig-status.json; the dry runs print a script that leaves a mark
/// (the install script then makes ~/after-admin.json the status, when
/// there is one); `install --shell-only` writes ~/shell-block (and fails
/// while ~/shell-fails exists), and its `--status` says whether that is
/// there.
const FAKE_EARWIG: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/earwig-calls"
case "$*" in
    "--version") echo "earwig 0.2.0" ;;
    "install --status --json") cat "$HOME/earwig-status.json" ;;
    "install --shell-only --status --json")
        if [ -f "$HOME/shell-block" ]; then echo '{"schema":1,"installed":true,"shell":[]}'
        else echo '{"schema":1,"installed":false,"shell":[]}'; exit 1; fi ;;
    "install --shell-only")
        if [ -f "$HOME/shell-fails" ]; then echo "earwig: $HOME/.zshrc: Permission denied" >&2; exit 1; fi
        echo block >> "$HOME/shell-block"
        echo "earwig: added the earwig block to $HOME/.zshrc" ;;
    "install --dry-run") printf '#!/bin/sh\n# fake install script\necho install >> "$HOME/admin-ran"\nif [ -f "$HOME/after-admin.json" ]; then cp "$HOME/after-admin.json" "$HOME/earwig-status.json"; fi\n' ;;
    "uninstall --dry-run") printf '#!/bin/sh\n# fake uninstall script\necho uninstall >> "$HOME/admin-ran"\n' ;;
    *) echo "fake earwig: unexpected $*" >&2; exit 9 ;;
esac
"#;

/// A fake sudo: records its arguments and runs them (no privilege).
const FAKE_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
exec "$@"
"#;

/// A fake sudo whose password prompt was cancelled: records, runs nothing.
const CANCELLED_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
echo "sudo: a password is required" >&2
exit 1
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
    status_file(f, "earwig-status.json", state, installed, current);
}

/// What `earwig install --status --json` says once the fake install
/// script ran.
fn after_admin(f: &Fixture, state: &str) {
    status_file(f, "after-admin.json", state, true, true);
}

fn status_file(f: &Fixture, name: &str, state: &str, installed: bool, current: bool) {
    write(
        &f.home().join(name),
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

/// How often earwig was called with exactly `args`.
fn called(f: &Fixture, args: &str) -> usize {
    calls(f).iter().filter(|c| *c == args).count()
}

fn shell_installed(f: &Fixture) -> bool {
    f.home().join("shell-block").exists()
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
fn status_and_doctor_name_the_capture_mode_and_no_terminal_never_runs_sudo() {
    let f = fixture();
    // Not installed: no line, nothing asked.
    assert!(!f.ok(&["status"]).contains("capture"));
    assert!(calls(&f).is_empty());

    // Away from a terminal: capture is left with one line, every time.
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    let skipped = "earwig: packet capture not set up: sudo needs your password at a terminal, and this run has none. Earwig works in reduced mode until `./klug admin earwig` (at a terminal) sets it up";
    assert!(out.contains(skipped), "{out}");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains(skipped), "{out}");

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
    // set up the shell integration (no sudo); sudo was never run.
    for c in calls(&f) {
        assert!(
            [
                "--version",
                "install --status --json",
                "install --shell-only --status --json",
                "install --shell-only"
            ]
            .contains(&c.as_str()),
            "unexpected earwig call: {c}"
        );
    }
    assert_eq!(called(&f, "install --shell-only"), 1);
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

// ---------------------------------------------------------------- after the install

/// The statement printed before sudo asks, for capture off.
const STATEMENT: [&str; 4] = [
    "  earwig: packet capture, for programs earwig did not start, needs read access to /dev/bpf*, which macOS gives only to root. So, once, as root:",
    "    an access_bpf group with you in it, and a job that lets that group read /dev/bpf* at every boot:",
    "      /Library/klug-test-never-there/local.earwig.ChmodBPF.plist",
    "  earwig: sudo asks your password for this now (Ctrl-C skips it: Earwig then works in reduced mode). `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
];

#[test]
fn setup_at_a_terminal_installs_the_shell_block_and_sets_up_capture_without_a_question() {
    let f = fixture();
    f.terminal(true);
    after_admin(&f, "needs_relogin");
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    // The shell integration, through earwig's own command.
    assert!(shell_installed(&f), "{out}");
    assert!(
        out.contains(&format!(
            "earwig: added the earwig block to {}/.zshrc",
            f.home().display()
        )),
        "{out}"
    );
    // What changes and why, before sudo; no y/n question.
    assert!(out.contains(&STATEMENT.join("\n")), "{out}");
    assert!(!out.contains("[y/N]"), "{out}");
    let sudo = sudo_calls(&f);
    assert_eq!(sudo.lines().count(), 1, "{sudo}");
    assert!(sudo.starts_with("/bin/sh ") && sudo.contains("/tmp/earwig-admin-"));
    assert_eq!(admin_ran(&f), "install\n");
    assert!(tmp_files(&f).is_empty(), "{:?}", tmp_files(&f));
    assert!(
        out.contains("earwig: packet capture is set up; log out and back in for it to apply"),
        "{out}"
    );
    // The shell step comes first (no password), and the run ends well.
    assert!(out.find("added the earwig block").unwrap() < out.find(STATEMENT[0]).unwrap());
    assert!(!out.contains("needs you: earwig"), "{out}");
    assert_eq!(f.state("earwig").0, "ok");

    // Already set up: the next update asks nothing and rewrites nothing.
    for state in ["needs_relogin", "ready"] {
        status_is(&f, state, true, true);
        let out = f.ok(&["update", "--no-pull"]);
        assert!(
            out.contains("earwig: shell integration: already set up"),
            "{out}"
        );
        if state == "ready" {
            assert!(
                out.contains("earwig: packet capture: already set up"),
                "{out}"
            );
        }
        assert!(!out.contains("needs read access"), "{out}");
    }
    assert_eq!(sudo_calls(&f).lines().count(), 1);
    assert_eq!(called(&f, "install --shell-only"), 1);
    assert_eq!(called(&f, "install --dry-run"), 1);
}

#[test]
fn an_older_or_partial_capture_is_brought_up_to_date_and_klug_install_does_it_too() {
    let f = fixture();
    f.terminal(true);
    after_admin(&f, "ready");
    status_is(&f, "ready", true, false);
    let out = f.ok(&["install", "earwig"]);
    assert!(
        out.contains("earwig: packet capture was set up by an older Earwig; its boot job is brought up to date, as root:"),
        "{out}"
    );
    assert!(out.contains("earwig: packet capture is on"), "{out}");
    assert!(shell_installed(&f));
    status_is(&f, "partial", true, true);
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert!(
        out.contains("earwig: packet capture is partly set up (partly installed; missing: the boot script); the rest is done, as root:"),
        "{out}"
    );
    assert_eq!(admin_ran(&f), "install\ninstall\n");
}

#[test]
fn away_from_a_terminal_the_install_succeeds_with_one_line_and_no_sudo() {
    let f = fixture();
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(shell_installed(&f), "{out}");
    let header = "== 7. earwig: shell integration and packet capture";
    assert!(out.contains(header), "{out}");
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("packet capture") && *l != header)
        .collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].contains("`./klug admin earwig` (at a terminal) sets it up"));
    // The ending names it.
    assert!(
        lines[1].contains("needs you: earwig packet capture: `./klug admin earwig`"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(called(&f, "install --dry-run"), 0);
    assert_eq!(f.state("earwig").0, "ok");
}

#[test]
fn a_cancelled_sudo_leaves_earwig_installed_and_update_does_not_ask_again() {
    let mut f = fixture();
    let cancel = f.root.join("cancelled-sudo");
    executable(&cancel, CANCELLED_SUDO);
    f.set_env(klug::admin::SUDO_ENV, cancel.to_str().unwrap());
    f.terminal(true);
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("earwig: packet capture not set up (sudo was cancelled or failed: exit 1); Earwig is installed and works in reduced mode. `./klug admin earwig` sets it up later"),
        "{out}"
    );
    assert!(out.contains("needs you: earwig packet capture"), "{out}");
    assert_eq!(f.state("earwig").0, "ok");
    assert!(shell_installed(&f));
    assert_eq!(admin_ran(&f), "");
    // update: no second password question after a try that did not finish.
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        out.contains("the last try did not finish. `./klug admin earwig` sets it up (or `./klug setup earwig` asks again)"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f).lines().count(), 1);
    // Naming it asks again; this time sudo works.
    f.set_env(
        klug::admin::SUDO_ENV,
        f.root.join("fake-sudo").to_str().unwrap(),
    );
    after_admin(&f, "ready");
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert!(out.contains("earwig: packet capture is on"), "{out}");
    assert_eq!(admin_ran(&f), "install\n");
    // A sudo that cannot even start: still a success, with the reason.
    status_is(&f, "not_installed", false, false);
    f.set_env(klug::admin::SUDO_ENV, "/nonexistent/sudo");
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("packet capture not set up (could not run /nonexistent/sudo"),
        "{out}"
    );
}

#[test]
fn no_admin_and_no_shell_are_remembered_on_this_machine() {
    let f = fixture();
    f.terminal(true);
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull", "--admin", "--no-admin"]);
    assert_eq!(code, 2, "{out}");
    let out = f.ok(&["setup", "earwig", "--no-pull", "--no-admin", "--no-shell"]);
    assert!(
        out.contains(
            "shell integration left out on this machine (--no-shell; `--shell` puts it back)"
        ),
        "{out}"
    );
    assert!(
        out.contains("earwig: packet capture is off (reduced mode; left out on this machine, --no-admin): `./klug admin earwig` sets it up"),
        "{out}"
    );
    assert!(!out.contains("needs you: earwig"), "{out}");
    // Later updates leave both out, quietly (not even the phase's header).
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("packet capture"), "{out}");
    assert!(!out.contains("shell integration"), "{out}");
    assert!(!shell_installed(&f));
    assert_eq!(called(&f, "install --shell-only"), 0);
    assert_eq!(called(&f, "install --dry-run"), 0);
    assert_eq!(sudo_calls(&f), "");
    // Put back, one at a time.
    after_admin(&f, "ready");
    let out = f.ok(&["update", "--no-pull", "--shell"]);
    assert!(shell_installed(&f), "{out}");
    assert_eq!(sudo_calls(&f), "");
    let out = f.ok(&["update", "--no-pull", "--admin"]);
    assert!(out.contains("earwig: packet capture is on"), "{out}");
    assert_eq!(sudo_calls(&f).lines().count(), 1);
    // klug admin earwig stays the manual way, whatever was chosen.
    let out = f.ok(&["admin", "earwig", "--dry-run"]);
    assert!(out.contains("nothing to do"), "{out}");
}

#[test]
fn a_scratch_or_test_run_never_reaches_the_real_sudo() {
    let mut f = fixture();
    f.clear_env(klug::admin::SUDO_ENV);
    f.terminal(true);
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert!(
        out.contains("earwig: packet capture not set up: a scratch or test run never runs the real sudo. `./klug admin earwig` sets it up"),
        "{out}"
    );
    assert_eq!(called(&f, "install --dry-run"), 0);
    assert_eq!(admin_ran(&f), "");
}

#[test]
fn a_failing_shell_step_is_one_line_and_the_run_carries_on() {
    let f = fixture();
    write(&f.home().join("shell-fails"), "");
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!(
            "earwig: shell integration not installed (earwig: {}/.zshrc: Permission denied); Earwig itself is installed. `~/bin/earwig install --shell-only` tries again",
            f.home().display()
        )),
        "{out}"
    );
    assert_eq!(f.state("earwig").0, "ok");
    // Fixed: the next update installs it.
    std::fs::remove_file(f.home().join("shell-fails")).unwrap();
    f.ok(&["update", "--no-pull"]);
    assert!(shell_installed(&f));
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

// ---------------------------------------------------------------- Linux

/// The fixture on Linux: earwig allowed there, its system paths both
/// macOS's and Linux's (the capture helper under /usr/local/lib/earwig/),
/// and `earwig install --status --json` in Linux's words.
fn linux_fixture() -> Fixture {
    let manifest = MANIFEST
        .replace(
            "platforms = [\"macos\"]",
            "platforms = [\"macos\", \"linux\"]",
        )
        .replace(
            "system = [\"/Library/klug-test-never-there/local.earwig.ChmodBPF.plist\"]",
            "system = [\"/Library/klug-test-never-there/local.earwig.ChmodBPF.plist\", \"/usr/local/lib/earwig/klug-test-never-there\"]",
        );
    let mut f =
        Fixture::with_installer(&manifest, &[("b", "2.0.0"), ("earwig", "0.2.0")], INSTALLER);
    f.ctx.os = "linux".to_string();
    executable(&f.home().join("fake-earwig"), FAKE_EARWIG);
    let sudo = f.root.join("fake-sudo");
    executable(&sudo, FAKE_SUDO);
    f.set_env(klug::admin::SUDO_ENV, sudo.to_str().unwrap());
    linux_status(&f, "earwig-status.json", "not_installed", false, false);
    f
}

fn linux_status(f: &Fixture, name: &str, state: &str, installed: bool, current: bool) {
    write(
        &f.home().join(name),
        &serde_json::json!({
            "schema": 1,
            "install": {
                "state": state,
                "summary": "partly installed; missing: the raw-socket capability",
                "facts": {
                    "os": "linux",
                    "helper_installed": installed,
                    "helper_current": current,
                    "helper_capable": installed,
                    "helper_runnable": installed,
                },
            },
        })
        .to_string(),
    );
}

/// The statement on Linux, for capture off.
const LINUX_STATEMENT: [&str; 4] = [
    "  earwig: packet capture, for programs earwig did not start, needs a raw socket, which Linux gives only to root or to a program with the cap_net_raw capability. So, once, as root:",
    "    a copy of earwig that may open raw sockets (cap_net_raw, nothing else), runnable by your group only; updates keep it:",
    "      /usr/local/lib/earwig/klug-test-never-there",
    "  earwig: sudo asks your password for this now (Ctrl-C skips it: Earwig then works in reduced mode). `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
];

#[test]
fn on_linux_setup_grants_capture_once_and_updates_never_ask_again() {
    let f = linux_fixture();
    // Away from a terminal: one line, no sudo, the run succeeds.
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("packet capture not set up: sudo needs your password at a terminal"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f), "");

    // At a terminal: Linux's words and paths only, then sudo, no question.
    f.terminal(true);
    linux_status(&f, "after-admin.json", "ready", true, true);
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert!(out.contains(&LINUX_STATEMENT.join("\n")), "{out}");
    assert!(!out.contains("/Library") && !out.contains("bpf"), "{out}");
    assert!(!out.contains("[y/N]"), "{out}");
    assert_eq!(sudo_calls(&f).lines().count(), 1);
    assert_eq!(admin_ran(&f), "install\n");
    assert!(out.contains("earwig: packet capture is on"), "{out}");

    // Granted: updates ask nothing (the helper is a copy, so a new
    // ~/.local/bin/earwig does not lose it).
    for _ in 0..2 {
        let out = f.ok(&["update", "--no-pull"]);
        assert!(
            out.contains("earwig: packet capture: already set up"),
            "{out}"
        );
    }
    assert_eq!(sudo_calls(&f).lines().count(), 1);
    assert_eq!(called(&f, "install --dry-run"), 1);
    assert!(f.ok(&["status"]).contains("earwig: capture on"));

    // A helper from an older earwig: brought up to date, in Linux's words.
    linux_status(&f, "earwig-status.json", "ready", true, false);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        out.contains("earwig: packet capture was set up by an older Earwig; its capture helper is brought up to date, as root:"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f).lines().count(), 2);
}

#[test]
fn on_linux_no_admin_is_honoured_and_admin_earwig_names_the_helper() {
    let f = linux_fixture();
    f.terminal(true);
    let out = f.ok(&["setup", "earwig", "--no-pull", "--no-admin"]);
    assert!(
        out.contains("earwig: packet capture is off (reduced mode; left out on this machine, --no-admin): `./klug admin earwig` sets it up"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(called(&f, "install --dry-run"), 0);
    // The manual way shows what it changes and runs nothing on no.
    f.answer(&["n"]);
    let out = f.ok(&["admin", "earwig"]);
    assert!(
        out.contains("  a root-owned copy of earwig with the raw-socket capability (cap_net_raw, nothing else) that only your group may run; earwig starts it to read packets:\n    /usr/local/lib/earwig/klug-test-never-there\n  It takes effect at once (attach again); updates keep it."),
        "{out}"
    );
    assert!(!out.contains("/Library"), "{out}");
    assert!(out.contains("nothing run"), "{out}");
    assert_eq!(sudo_calls(&f), "");
    // Undo with nothing there: says where it looked.
    let out = f.ok(&["admin", "earwig", "--undo"]);
    assert!(
        out.contains("nothing of earwig's is under /usr/local/lib/earwig; nothing to undo"),
        "{out}"
    );
    // The snapshot records Linux's system path only.
    f.ok(&["snapshot", "lx"]);
    let snap = read(&f.ctx.klug_home.join("snapshots/lx.json"));
    assert!(
        snap.contains("/usr/local/lib/earwig/klug-test-never-there"),
        "{snap}"
    );
    assert!(!snap.contains("ChmodBPF"), "{snap}");
}
