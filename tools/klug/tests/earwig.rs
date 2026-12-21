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
echo "$name" >> "$HOME/ran-order"
# Temporary admin rights that end while Earwig builds.
if [ "$name" = earwig ] && [ -f "$HOME/revoke-on-install" ]; then
    touch "$HOME/sudo-norights"
fi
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

/// A fake sudo: records its arguments and environment (to show no
/// password is ever there) and runs the command (no privilege). `-v`
/// (take the password) and `-k` (drop it) succeed at once; `-n` and
/// `-p <prompt>` are passed over. `-S -v` reads one line from stdin and
/// takes it only when it is ~/sudo-password (it records `ok` or `wrong`
/// in ~/sudo-stdin, never the line, and `second` when a second line came).
/// While ~/sudo-lapsed exists, `-n` fails as sudo's does with no valid
/// timestamp; while ~/sudo-norights exists, every call fails as for an
/// account that may not use sudo.
const FAKE_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
env >> "$HOME/sudo-env"
if [ -f "$HOME/sudo-norights" ]; then
    echo "Sorry, user $(id -un) may not run sudo on this host." >&2
    exit 1
fi
stdin=no
while [ $# -gt 0 ]; do
    case "$1" in
        -S) stdin=yes; shift ;;
        -n) if [ -f "$HOME/sudo-lapsed" ]; then echo "sudo: a password is required" >&2; exit 1; fi; shift ;;
        -p) shift 2 ;;
        -v)
            if [ "$stdin" = yes ]; then
                IFS= read -r pw || pw=""
                if [ -f "$HOME/sudo-password" ] && [ "$pw" = "$(cat "$HOME/sudo-password")" ]; then
                    echo ok >> "$HOME/sudo-stdin"; exit 0
                fi
                echo wrong >> "$HOME/sudo-stdin"
                echo "Sorry, try again." >&2
                if IFS= read -r pw; then echo second >> "$HOME/sudo-stdin"; fi
                exit 1
            fi
            exit 0 ;;
        -k) exit 0 ;;
        *) break ;;
    esac
done
exec "$@"
"#;

/// A fake sudo whose password prompt was cancelled: records, runs nothing.
const CANCELLED_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
echo "sudo: a password is required" >&2
exit 1
"#;

/// A fake sudo that never takes the password (three wrong ones).
const WRONG_PASSWORD_SUDO: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/sudo-calls"
echo "Sorry, try again." >&2
echo "Sorry, try again." >&2
echo "sudo: 3 incorrect password attempts" >&2
exit 1
"#;

/// The call that asks the password at the start of a run.
const ASKED: &str = "-v -p Password for sudo (Earwig's packet capture): ";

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

/// How often the password was asked at a run's start.
fn asked(f: &Fixture) -> usize {
    sudo_calls(f).lines().filter(|l| *l == ASKED).count()
}

/// The scripts run through sudo (`[-n] /bin/sh <file>`).
fn scripts_run(f: &Fixture) -> Vec<String> {
    sudo_calls(f)
        .lines()
        .filter(|l| l.contains("/bin/sh "))
        .map(str::to_string)
        .collect()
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
    "  earwig: with the administrator password sudo took at the start of this run. `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
];

/// What a first-time run says before sudo's prompt, at its start.
const START: &str = "  earwig: packet capture needs an administrator once; sudo asks your password now, so the rest of the run needs nothing from you (Ctrl-C skips it: Earwig then works in reduced mode)";
/// And once sudo took it.
const TAKEN: &str = "  earwig: password taken; packet capture is set up once Earwig is built, with no further question";

/// The password is asked at the start: after the plan, before the first
/// installer; the step after the build uses it with `sudo -n` (never a
/// prompt); `sudo -k` drops it when the run ends.
fn asked_at_the_start(f: &Fixture, out: &str) {
    let start = out
        .find(START)
        .unwrap_or_else(|| panic!("no start line:\n{out}"));
    assert!(out.contains(&format!("{START}\n{TAKEN}\n")), "{out}");
    assert!(out.find("== 2. the plan").unwrap() < start, "{out}");
    // Before the install phase, when there is one (none when nothing
    // changed), and before the keyring (Linux).
    for later in [". install and upgrade", ". the login keyring"] {
        if let Some(at) = out.find(later) {
            assert!(start < at, "asked after {later}:\n{out}");
        }
    }
    let calls = sudo_calls(f);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines.first(), Some(&ASKED), "{calls}");
    assert_eq!(lines.last(), Some(&"-k"), "{calls}");
    for s in scripts_run(f) {
        assert!(s.starts_with("-n /bin/sh "), "{calls}");
    }
}

#[test]
fn setup_at_a_terminal_installs_the_shell_block_and_sets_up_capture_without_a_question() {
    let f = fixture();
    f.terminal(true);
    after_admin(&f, "needs_relogin");
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    asked_at_the_start(&f, &out);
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
    let scripts = scripts_run(&f);
    assert_eq!(scripts.len(), 1, "{scripts:?}");
    assert!(scripts[0].starts_with("-n /bin/sh ") && scripts[0].contains("/tmp/earwig-admin-"));
    assert_eq!(admin_ran(&f), "install\n");
    assert!(tmp_files(&f).is_empty(), "{:?}", tmp_files(&f));
    assert!(
        out.contains("earwig: packet capture is set up; log out and back in for it to apply"),
        "{out}"
    );
    // Capture right after Earwig's install, then the shell step, both
    // before status and verify; and the run ends well.
    let capture = out.find(STATEMENT[0]).unwrap();
    assert!(out.find("ok: earwig 0.2.0").unwrap() < capture, "{out}");
    assert!(capture < out.find(". status").unwrap(), "{out}");
    assert!(
        capture < out.find("added the earwig block").unwrap(),
        "{out}"
    );
    assert!(!out.contains("needs you: earwig"), "{out}");
    assert_eq!(f.state("earwig").0, "ok");

    // Already set up: the next update asks nothing (no password at its
    // start, no sudo at all) and rewrites nothing.
    let before = sudo_calls(&f);
    for state in ["needs_relogin", "ready"] {
        status_is(&f, state, true, true);
        let out = f.ok(&["update", "--no-pull"]);
        assert!(!out.contains(START), "{out}");
        assert_eq!(sudo_calls(&f), before, "{out}");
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
    assert_eq!(asked(&f), 1);
    assert_eq!(scripts_run(&f).len(), 1);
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
    // Nothing was asked at the start either.
    assert!(!out.contains(START), "{out}");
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
    // Cancelled at the start: said there, and the run goes on.
    assert!(
        out.contains(&format!("{START}\n  earwig: no administrator password (sudo was cancelled or did not take the password: exit 1); everything else goes on as usual, Earwig in reduced mode, and the ending says how to set up packet capture later\n")),
        "{out}"
    );
    assert!(
        out.contains("earwig: packet capture not set up (sudo was cancelled or did not take the password: exit 1); Earwig is installed and works in reduced mode. `./klug admin earwig` sets it up later"),
        "{out}"
    );
    assert!(out.contains("needs you: earwig packet capture"), "{out}");
    assert_eq!(f.state("earwig").0, "ok");
    assert!(shell_installed(&f));
    assert_eq!(admin_ran(&f), "");
    // Only the one question at the start: no sudo after it, no `-k`.
    assert_eq!(sudo_calls(&f), format!("{ASKED}\n"));
    // update: no second password question after a try that did not finish.
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains(START), "{out}");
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
    assert!(out.contains(START), "{out}");
    assert_eq!(asked(&f), 1);
    assert_eq!(scripts_run(&f).len(), 1);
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
    // The ending names it too: the step runs mid-run, right after Earwig's
    // install, and its line may be far above.
    assert!(
        out.contains(&format!(
            "needs you: earwig shell integration: not installed (earwig: {}/.zshrc: Permission denied); `~/bin/earwig install --shell-only` tries again",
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
    "  earwig: with the administrator password sudo took at the start of this run. `./klug admin earwig --dry-run` shows the script; `--no-admin` leaves this step out.",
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
    assert!(!out.contains(START), "{out}");
    assert_eq!(sudo_calls(&f), "");

    // At a terminal: the password at the start, then Linux's words and
    // paths only, then the script with no question.
    f.terminal(true);
    linux_status(&f, "after-admin.json", "ready", true, true);
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    asked_at_the_start(&f, &out);
    assert!(out.contains(&LINUX_STATEMENT.join("\n")), "{out}");
    assert!(!out.contains("/Library") && !out.contains("bpf"), "{out}");
    assert!(!out.contains("[y/N]"), "{out}");
    assert_eq!(scripts_run(&f).len(), 1);
    assert_eq!(admin_ran(&f), "install\n");
    assert!(out.contains("earwig: packet capture is on"), "{out}");

    // Granted: updates ask nothing (the helper is a copy, so a new
    // ~/.local/bin/earwig does not lose it).
    let before = sudo_calls(&f);
    for _ in 0..2 {
        let out = f.ok(&["update", "--no-pull"]);
        assert!(
            out.contains("earwig: packet capture: already set up"),
            "{out}"
        );
        assert!(!out.contains(START), "{out}");
    }
    assert_eq!(sudo_calls(&f), before);
    assert_eq!(called(&f, "install --dry-run"), 1);
    assert!(f.ok(&["status"]).contains("earwig: capture on"));

    // A helper from an older earwig: the update's start asks, then it is
    // brought up to date, in Linux's words.
    linux_status(&f, "earwig-status.json", "ready", true, false);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(out.contains(&format!("{START}\n{TAKEN}\n")), "{out}");
    assert!(
        out.contains("earwig: packet capture was set up by an older Earwig; its capture helper is brought up to date, as root:"),
        "{out}"
    );
    assert_eq!(asked(&f), 2);
    assert_eq!(scripts_run(&f).len(), 2);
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

// ---------------------------------------------------------------- the password at the start

/// Sets what the installed earwig says about capture, in macOS's or
/// Linux's words.
fn state_is(f: &Fixture, linux: bool, file: &str, state: &str, installed: bool, current: bool) {
    if linux {
        linux_status(f, file, state, installed, current);
    } else {
        status_file(f, file, state, installed, current);
    }
}

/// Runs `args` and says whether its start asked the password.
fn asks(f: &Fixture, args: &[&str]) -> (bool, String) {
    let n = asked(f);
    let out = f.ok(args);
    let did = asked(f) > n;
    assert_eq!(did, out.contains(START), "{out}");
    (did, out)
}

fn the_start_asks_only_when_capture_will_need_it(mut f: Fixture, linux: bool) {
    f.terminal(true);
    // No earwig yet, nothing of it under /Library or /usr/local/lib: asked.
    state_is(&f, linux, "after-admin.json", "ready", true, true);
    let (did, out) = asks(&f, &["setup", "earwig", "--no-pull"]);
    assert!(did, "{out}");
    asked_at_the_start(&f, &out);

    // Then the installed earwig's status decides, before anything is built.
    for (state, installed, current, want) in [
        ("ready", true, true, false),
        ("needs_relogin", true, true, false),
        ("ready", true, false, true),
        ("partial", true, true, true),
        ("not_installed", false, false, true),
    ] {
        state_is(&f, linux, "earwig-status.json", state, installed, current);
        let (did, out) = asks(&f, &["update", "--no-pull"]);
        assert_eq!(did, want, "{state} {installed} {current}:\n{out}");
        if want {
            asked_at_the_start(&f, &out);
            assert!(out.contains("earwig: packet capture is on"), "{out}");
        }
    }
    // Cannot tell (unreadable status): not asked.
    write(&f.home().join("earwig-status.json"), "oops");
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(!did && out.contains("packet capture: cannot tell"), "{out}");

    // Refused once: update does not ask again; `setup earwig` does.
    state_is(
        &f,
        linux,
        "earwig-status.json",
        "not_installed",
        false,
        false,
    );
    let cancel = f.root.join("cancelled-sudo");
    executable(&cancel, CANCELLED_SUDO);
    f.set_env(klug::admin::SUDO_ENV, cancel.to_str().unwrap());
    assert!(asks(&f, &["update", "--no-pull"]).0);
    assert!(!asks(&f, &["update", "--no-pull"]).0);
    let fake = f.root.join("fake-sudo");
    f.set_env(klug::admin::SUDO_ENV, fake.to_str().unwrap());
    assert!(!asks(&f, &["update", "--no-pull"]).0);
    let (did, out) = asks(&f, &["setup", "earwig", "--no-pull"]);
    assert!(did && out.contains("earwig: packet capture is on"), "{out}");

    // Left out here: never asked, capture off or not; `--admin` asks again.
    state_is(
        &f,
        linux,
        "earwig-status.json",
        "not_installed",
        false,
        false,
    );
    assert!(!asks(&f, &["update", "--no-pull", "--no-admin"]).0);
    assert!(!asks(&f, &["update", "--no-pull"]).0);
    assert!(asks(&f, &["update", "--no-pull", "--admin"]).0);

    // Not at a terminal: never asked; the same one line as before.
    state_is(
        &f,
        linux,
        "earwig-status.json",
        "not_installed",
        false,
        false,
    );
    f.terminal(false);
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(!did, "{out}");
    assert!(
        out.contains("needs you: earwig packet capture: `./klug admin earwig` at a terminal"),
        "{out}"
    );

    // Earwig not selected: never asked, never looked at.
    f.terminal(true);
    f.ok(&["deselect", "earwig"]);
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(!did && !out.contains("earwig"), "{out}");
}

#[test]
fn on_macos_the_start_asks_only_when_capture_will_need_it() {
    the_start_asks_only_when_capture_will_need_it(fixture(), false);
}

#[test]
fn on_linux_the_start_asks_only_when_capture_will_need_it() {
    the_start_asks_only_when_capture_will_need_it(linux_fixture(), true);
}

#[test]
fn a_wrong_password_at_the_start_skips_only_earwigs_step() {
    for linux in [false, true] {
        let mut f = if linux { linux_fixture() } else { fixture() };
        let wrong = f.root.join("wrong-sudo");
        executable(&wrong, WRONG_PASSWORD_SUDO);
        f.set_env(klug::admin::SUDO_ENV, wrong.to_str().unwrap());
        f.terminal(true);
        // b is installed by the same run, after the refused password.
        let (code, out) = f.klug(&["setup", "b", "earwig", "--no-pull"]);
        assert_eq!(code, 0, "{out}");
        assert!(f.ran("b"), "{out}");
        let said = out
            .find("  earwig: no administrator password (sudo was cancelled or did not take the password: exit 1)")
            .unwrap_or_else(|| panic!("{out}"));
        // Said at the start, before anything was built; the rest installed.
        assert!(said < out.find(". install and upgrade").unwrap(), "{out}");
        assert_eq!(f.state("b").0, "ok");
        assert_eq!(f.state("earwig").0, "ok");
        assert!(shell_installed(&f), "{out}");
        // One line at the end with the command.
        assert!(
            out.contains("needs you: earwig packet capture: `./klug admin earwig` at a terminal (your password, once)"),
            "{out}"
        );
        assert_eq!(sudo_calls(&f), format!("{ASKED}\n"));
        assert_eq!(admin_ran(&f), "");
    }
}

#[test]
fn a_run_that_stops_after_the_start_still_drops_the_password() {
    let f = fixture();
    f.terminal(true);
    // Earwig's installer fails (no binary to copy): the run stops.
    std::fs::remove_file(f.home().join("fake-earwig")).unwrap();
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains(START), "{out}");
    let calls = sudo_calls(&f);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines.first(), Some(&ASKED), "{calls}");
    assert_eq!(lines.last(), Some(&"-k"), "{calls}");
    assert!(scripts_run(&f).is_empty(), "{calls}");
}

#[test]
fn a_lapsed_password_is_not_asked_again_mid_run() {
    let f = fixture();
    f.terminal(true);
    // sudo took the password at the start; by the step it no longer holds
    // (the fake's `-n` fails), so the step says so instead of asking.
    write(&f.home().join("sudo-lapsed"), "");
    let (code, out) = f.klug(&["setup", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(TAKEN), "{out}");
    assert!(
        out.contains("earwig: packet capture not set up: the administrator password from the start of this run has run out (sudo's own timeout)"),
        "{out}"
    );
    assert!(out.contains("needs you: earwig packet capture"), "{out}");
    assert!(scripts_run(&f).is_empty());
    // Not counted as refused: the next update asks again at its start.
    std::fs::remove_file(f.home().join("sudo-lapsed")).unwrap();
    after_admin(&f, "ready");
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(did && out.contains("earwig: packet capture is on"), "{out}");
}

#[test]
fn an_older_capture_found_only_after_the_build_waits_for_the_next_start() {
    let f = fixture();
    f.terminal(true);
    after_admin(&f, "ready");
    f.ok(&["setup", "earwig", "--no-pull"]);
    status_is(&f, "ready", true, true);
    // Earwig 0.2.1, whose own status says the boot job is older; the
    // installed 0.2.0 says on, so the start asks nothing, and the step
    // after the build asks nothing either.
    executable(
        &f.home().join("fake-earwig"),
        &FAKE_EARWIG
            .replace("echo \"earwig 0.2.0\"", "echo \"earwig 0.2.1\"")
            .replace(
                "cat \"$HOME/earwig-status.json\" ;;",
                "cat \"$HOME/older.json\" ;;",
            )
            .replace(
                "\"$HOME/earwig-status.json\"; fi",
                "\"$HOME/older.json\"; fi",
            ),
    );
    status_file(&f, "older.json", "ready", true, false);
    write(&f.product("earwig").join("VERSION"), "0.2.1");
    let toml = std::fs::read_to_string(f.ctx.repo.join("klug.toml"))
        .unwrap()
        .replace("tag = \"v0.2.0\"", "tag = \"v0.2.1\"");
    f.manifest(&toml);
    f.commit("earwig 0.2.1");
    let before = sudo_calls(&f);
    let (code, out) = f.klug(&["update", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains(START), "{out}");
    assert!(
        out.contains("earwig: packet capture not set up: capture set up by an older Earwig, found only once this run's earwig was built, so its start asked no password. The next `./klug update` asks at its start (or `./klug admin earwig` now)"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f), before, "{out}");
    // The next update's start asks (the installed earwig is the new one),
    // and brings it up to date.
    after_admin(&f, "ready");
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(did && out.contains("earwig: packet capture is on"), "{out}");
}

#[test]
fn the_keepalive_renews_until_dropped_then_drops_the_password() {
    let f = fixture();
    let log = f.root.join("keepalive-calls");
    let sudo = f.root.join("log-sudo");
    executable(&sudo, "#!/bin/sh\necho \"$*\" >> \"$LOG\"\n");
    let k = klug::admin::Keepalive::start(
        sudo,
        vec![("LOG".to_string(), log.display().to_string())],
        std::time::Duration::from_millis(30),
    );
    let t = std::time::Instant::now();
    while read(&log).lines().count() < 3 {
        assert!(t.elapsed().as_secs() < 10, "no renewals: {}", read(&log));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(k);
    let calls = read(&log);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines.last(), Some(&"-k"), "{calls}");
    assert!(
        lines[..lines.len() - 1].iter().all(|l| *l == "-n -v"),
        "{calls}"
    );
    // Nothing renews after it.
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(read(&log), calls);
}

/// The child for the Ctrl-C test below: does nothing unless that test
/// started it (KLUG_TEST_KEEPALIVE_DIR).
#[test]
fn keepalive_child_for_the_ctrl_c_test() {
    let Ok(dir) = std::env::var("KLUG_TEST_KEEPALIVE_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    // As klug while it builds. (This process may have been started while
    // another test in the parent ignored SIGINT around its fake sudo.)
    // SAFETY: plain signal(2) call before any thread of ours starts.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
    }
    let _k = klug::admin::Keepalive::start(
        dir.join("sudo"),
        vec![("LOG".to_string(), dir.join("calls").display().to_string())],
        std::time::Duration::from_millis(30),
    );
    std::thread::sleep(std::time::Duration::from_secs(30));
}

#[test]
fn ctrl_c_ends_the_keepalive_with_klug_and_leaves_nothing_running() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let f = fixture();
    let dir = f.root.join("ctrl-c");
    std::fs::create_dir_all(&dir).unwrap();
    // Each renewal records its pid and takes a while, so one is running
    // when Ctrl-C comes.
    executable(
        &dir.join("sudo"),
        "#!/bin/sh\necho \"$$ $*\" >> \"$LOG\"\nsleep 0.2\n",
    );
    let log = dir.join("calls");
    // Its own process group, as a terminal's foreground job is.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "keepalive_child_for_the_ctrl_c_test",
            "--test-threads",
            "1",
        ])
        .env("KLUG_TEST_KEEPALIVE_DIR", &dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let t = std::time::Instant::now();
    while read(&log).lines().count() < 2 {
        assert!(t.elapsed().as_secs() < 20, "no renewals");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Ctrl-C: SIGINT to the whole foreground group.
    let pgid = child.id() as i32;
    // SAFETY: kill(2) on the child's own process group.
    assert_eq!(unsafe { libc::kill(-pgid, libc::SIGINT) }, 0);
    let st = child.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGINT), "{st:?}");
    std::thread::sleep(std::time::Duration::from_millis(500));
    let calls = read(&log);
    // Nothing renews after it, and no renewal is left running.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(read(&log), calls);
    for l in calls.lines() {
        let pid: i32 = l.split_whitespace().next().unwrap().parse().unwrap();
        // SAFETY: kill(2) with signal 0 only asks whether pid exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "renewal {pid} still running: {calls}");
    }
    assert!(!calls.contains("-k"), "{calls}");
}

// ---------------------------------------------------------------- one password for both

/// What the run says before a login password that is offered to sudo too.
const SHARED: &str = "  earwig: packet capture needs an administrator once; the login password asked next is offered to sudo for it too, so the rest of the run needs nothing from you";
/// sudo took the login password.
const SAME: &str = "  earwig: sudo took the same password; packet capture is set up once Earwig is built, with no further question";
/// It did not.
const NOT_SAME: &str = "  earwig: the login password is not your sudo password here; sudo asks its own (Ctrl-C skips it: Earwig then works in reduced mode)";
/// The offer to sudo: `-S -v -p ''`.
const OFFERED: &str = "-S -v -p ";

/// The Linux fixture with Pluck, whose installer needs the login keyring,
/// on a session bus; the keyring locked with `password`.
fn keyring_fixture(password: &str) -> Fixture {
    let manifest = MANIFEST
        .replace("order = [\"b\", \"earwig\"]", "order = [\"b\", \"pluck\", \"earwig\"]")
        .replace(
            "platforms = [\"macos\"]",
            "platforms = [\"macos\", \"linux\"]",
        )
        .replace(
            "system = [\"/Library/klug-test-never-there/local.earwig.ChmodBPF.plist\"]",
            "system = [\"/Library/klug-test-never-there/local.earwig.ChmodBPF.plist\", \"/usr/local/lib/earwig/klug-test-never-there\"]",
        )
        + "\n[tenant.pluck]\nupstream = \"none\"\ntag = \"v1.0.0\"\nbinaries = [\"~/bin/pluck\"]\nversion = [\"~/bin/pluck\", \"--version\"]\ninstall = [\"scripts/install.sh\"]\nupgrade = [\"scripts/install.sh\", \"--upgrade\"]\n";
    let mut f = Fixture::with_installer(
        &manifest,
        &[("b", "2.0.0"), ("pluck", "1.0.0"), ("earwig", "0.2.0")],
        INSTALLER,
    );
    f.ctx.os = "linux".to_string();
    f.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    executable(&f.home().join("fake-earwig"), FAKE_EARWIG);
    let sudo = f.root.join("fake-sudo");
    executable(&sudo, FAKE_SUDO);
    f.set_env(klug::admin::SUDO_ENV, sudo.to_str().unwrap());
    linux_status(&f, "earwig-status.json", "not_installed", false, false);
    linux_status(&f, "after-admin.json", "ready", true, true);
    *f.fake.collection.borrow_mut() = Some(klug::probe::Collection::Locked);
    *f.fake.keyring_password.borrow_mut() = Some(password.to_string());
    // Login is there, locked: unlocking it takes the password once.
    write(
        &f.home().join(".local/share/keyrings/login.keyring"),
        "fake",
    );
    f.terminal(true);
    f
}

/// Every file under `dir`, read as bytes.
fn files_under(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return v;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            v.extend(files_under(&p));
        } else if let Ok(b) = std::fs::read(&p) {
            v.push((p, b));
        }
    }
    v
}

/// `secret` is nowhere klug writes or sudo saw: not in the output, sudo's
/// argv or environment, klug's logs, registry or snapshots.
fn never_written(f: &Fixture, out: &str, secret: &str) {
    assert!(!out.contains(secret), "{out}");
    assert!(!sudo_calls(f).contains(secret), "{}", sudo_calls(f));
    assert!(!read(&f.home().join("sudo-env")).contains(secret));
    for (p, b) in files_under(&f.ctx.klug_home) {
        assert!(
            !b.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{} holds the password",
            p.display()
        );
    }
}

fn ran_order(f: &Fixture) -> String {
    read(&f.home().join("ran-order"))
}

#[test]
fn on_linux_one_login_password_serves_the_keyring_and_sudo() {
    let f = keyring_fixture("hunter2");
    write(&f.home().join("sudo-password"), "hunter2");
    f.answer(&["hunter2"]);
    let out = f.ok(&["setup", "pluck", "earwig", "--no-pull"]);
    // One prompt, named for both; sudo took it on stdin; no sudo prompt.
    assert!(
        out.contains(&format!("{SHARED}\n{}", klug::admin::SHARED_KEYRING_PROMPT)),
        "{out}"
    );
    assert!(out.contains(SAME), "{out}");
    assert!(!out.contains(START), "{out}");
    assert_eq!(asked(&f), 0, "{}", sudo_calls(&f));
    assert_eq!(read(&f.home().join("sudo-stdin")), "ok\n");
    assert_eq!(sudo_calls(&f).lines().next(), Some(OFFERED));
    assert_eq!(*f.fake.unlocks.borrow(), ["hunter2"]);
    // Before anything was built; Earwig first, its capture right after it.
    assert!(out.find(SAME).unwrap() < out.find(". install and upgrade").unwrap());
    assert!(out.contains("earwig goes first"), "{out}");
    assert_eq!(ran_order(&f), "earwig\npluck\n");
    let on = out.find("earwig: packet capture is on").unwrap();
    assert!(on < out.find("==> [2/2] pluck").unwrap(), "{out}");
    assert_eq!(f.state("pluck").0, "ok");
    never_written(&f, &out, "hunter2");
}

#[test]
fn on_linux_a_different_sudo_password_costs_one_try_then_sudo_asks() {
    let f = keyring_fixture("hunter2");
    write(&f.home().join("sudo-password"), "other-pass");
    f.answer(&["hunter2"]);
    let out = f.ok(&["setup", "pluck", "earwig", "--no-pull"]);
    assert!(out.contains(&format!("{NOT_SAME}\n{TAKEN}\n")), "{out}");
    // One offer, one line on its stdin, then sudo's own prompt once.
    assert_eq!(read(&f.home().join("sudo-stdin")), "wrong\n");
    assert_eq!(asked(&f), 1);
    assert!(out.contains("earwig: packet capture is on"), "{out}");
    never_written(&f, &out, "hunter2");
}

#[test]
fn on_linux_a_keyring_typo_never_reaches_sudo() {
    let f = keyring_fixture("hunter2");
    write(&f.home().join("sudo-password"), "hunter2");
    f.answer(&["hunter3", "hunter2"]);
    let out = f.ok(&["setup", "pluck", "earwig", "--no-pull"]);
    assert!(out.contains("that password did not unlock Login"), "{out}");
    assert_eq!(*f.fake.unlocks.borrow(), ["hunter3", "hunter2"]);
    // Only the password that unlocked Login was offered, once.
    assert_eq!(read(&f.home().join("sudo-stdin")), "ok\n");
    assert_eq!(asked(&f), 0);
    never_written(&f, &out, "hunter3");
}

#[test]
fn on_linux_an_account_sudo_refuses_installs_the_rest() {
    // Linux can't tell without a password whether sudo will let this
    // account in: the offer and sudo's own prompt are both refused.
    let f = keyring_fixture("hunter2");
    write(&f.home().join("sudo-norights"), "");
    f.answer(&["hunter2"]);
    let (code, out) = f.klug(&["setup", "pluck", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(NOT_SAME), "{out}");
    assert!(
        out.contains("  earwig: no administrator password (sudo was cancelled or did not take the password: exit 1)"),
        "{out}"
    );
    assert_eq!(f.state("pluck").0, "ok");
    assert_eq!(f.state("earwig").0, "ok");
    // No password taken: the order is the usual one.
    assert!(!out.contains("earwig goes first"), "{out}");
    assert_eq!(ran_order(&f), "pluck\nearwig\n");
    assert!(out.contains("needs you: earwig packet capture"), "{out}");
}

#[test]
fn on_linux_the_keyring_alone_is_asked_as_before() {
    // Earwig's capture already on: the keyring's own prompt, no sudo.
    let f = keyring_fixture("hunter2");
    f.ok(&["setup", "earwig", "--no-pull", "--no-admin"]);
    linux_status(&f, "earwig-status.json", "ready", true, true);
    f.ok(&["update", "--no-pull", "--admin"]);
    let before = sudo_calls(&f);
    f.answer(&["hunter2"]);
    let out = f.ok(&["setup", "pluck", "--no-pull"]);
    assert!(out.contains("login password: "), "{out}");
    assert!(!out.contains(SHARED), "{out}");
    assert_eq!(sudo_calls(&f), before, "{out}");
}

#[test]
fn on_macos_the_keychain_password_is_offered_to_sudo_once() {
    // The keychain prompt itself needs the real login keychain, so this
    // drives what follows it: AtStart with the password it accepted.
    let f = fixture();
    f.terminal(true);
    let m = klug::manifest::Manifest::load(&f.ctx.repo).unwrap();
    let reg = klug::registry::Registry::open(&f.ctx.klug_home).unwrap();
    let tenants = vec!["earwig".to_string()];
    let auto = klug::admin::Auto::default();
    let start = |out: &mut Vec<u8>| {
        klug::admin::AtStart::decide(&f.ctx, out, &m, &reg, &tenants, &tenants, &auto).unwrap()
    };

    // The same password: taken, no prompt.
    write(&f.home().join("sudo-password"), "hunter2");
    let mut out = Vec::new();
    let mut at = start(&mut out);
    assert!(at.wants());
    at.announce(&mut out).unwrap();
    at.ask(&f.ctx, &mut out, &reg, Some("hunter2"), true)
        .unwrap();
    assert_eq!(at.start(), klug::admin::Start::Ready);
    assert!(at.holds());
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text, format!("{SHARED}\n{SAME}\n"));
    assert_eq!(asked(&f), 0);
    drop(at);
    assert_eq!(sudo_calls(&f).lines().last(), Some("-k"));

    // Another password for sudo: one line, then sudo's own prompt.
    write(&f.home().join("sudo-password"), "other-pass");
    let mut out = Vec::new();
    let mut at = start(&mut out);
    at.ask(&f.ctx, &mut out, &reg, Some("hunter2"), true)
        .unwrap();
    assert_eq!(at.start(), klug::admin::Start::Ready);
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text, format!("{NOT_SAME}\n{TAKEN}\n"));
    assert_eq!(asked(&f), 1);
    drop(at);

    // The keychain prompt skipped (Enter): sudo asks its own.
    let mut out = Vec::new();
    let mut at = start(&mut out);
    at.ask(&f.ctx, &mut out, &reg, None, true).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.starts_with("  earwig: sudo asks its own password (Ctrl-C skips it"),
        "{text}"
    );
    assert_eq!(asked(&f), 2);
    assert_eq!(read(&f.home().join("sudo-stdin")), "ok\nwrong\n");
    drop(at);
    assert!(!sudo_calls(&f).contains("hunter2"));
    assert!(!read(&f.home().join("sudo-env")).contains("hunter2"));
}

// ---------------------------------------------------------------- temporary admin rights

const NO_RIGHTS: &str = "  earwig: packet capture needs administrator rights, which this account does not have right now; the run installs everything else, and once you have them `./klug admin earwig` does that one step in a few seconds";
const NO_RIGHTS_NEED: &str = "needs you: earwig packet capture: needs administrator rights, which this account does not have right now; once it has them, `./klug admin earwig` (a few seconds)";

#[test]
fn without_admin_rights_nothing_is_asked_and_the_next_run_looks_again() {
    let f = fixture();
    f.terminal(true);
    f.fake.admin.set(Some(false));
    let (code, out) = f.klug(&["setup", "b", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(NO_RIGHTS), "{out}");
    assert!(out.find(NO_RIGHTS).unwrap() < out.find(". install and upgrade").unwrap());
    assert!(out.contains(NO_RIGHTS_NEED), "{out}");
    assert!(!out.contains(START), "{out}");
    assert_eq!(sudo_calls(&f), "");
    assert_eq!(f.state("b").0, "ok");
    assert_eq!(f.state("earwig").0, "ok");
    assert_eq!(ran_order(&f), "b\nearwig\n");
    // `klug admin earwig` says so and runs nothing.
    let (code, out) = f.klug(&["admin", "earwig"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("this account has no administrator rights right now"),
        "{out}"
    );
    assert_eq!(sudo_calls(&f), "");
    // Not a refusal: with rights, the next update asks at its start.
    f.fake.admin.set(Some(true));
    after_admin(&f, "ready");
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(did && out.contains("earwig: packet capture is on"), "{out}");
}

#[test]
fn without_admin_rights_the_keyring_prompt_is_its_own() {
    let f = keyring_fixture("hunter2");
    f.fake.admin.set(Some(false));
    f.answer(&["hunter2"]);
    let out = f.ok(&["setup", "pluck", "earwig", "--no-pull"]);
    assert!(out.contains(NO_RIGHTS), "{out}");
    assert!(out.contains("login password: "), "{out}");
    assert!(!out.contains(SHARED), "{out}");
    assert_eq!(sudo_calls(&f), "");
}

#[test]
fn admin_rights_that_end_during_the_run_are_named_and_not_a_refusal() {
    let f = fixture();
    f.terminal(true);
    // Earwig's install takes the rights away (sudo then refuses this
    // account, whatever its timestamp).
    write(&f.home().join("revoke-on-install"), "");
    let (code, out) = f.klug(&["setup", "b", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(TAKEN), "{out}");
    assert!(
        out.contains("  earwig: packet capture not set up: administrator rights ended before Earwig was built; get them again, then `./klug admin earwig` (a few seconds)"),
        "{out}"
    );
    assert!(out.contains(NO_RIGHTS_NEED), "{out}");
    assert!(scripts_run(&f).is_empty());
    assert_eq!(f.state("b").0, "ok");
    // Not a refusal: rights back, the next update asks at its start.
    std::fs::remove_file(f.home().join("revoke-on-install")).unwrap();
    std::fs::remove_file(f.home().join("sudo-norights")).unwrap();
    after_admin(&f, "ready");
    let (did, out) = asks(&f, &["update", "--no-pull"]);
    assert!(did && out.contains("earwig: packet capture is on"), "{out}");
}

#[test]
fn earwig_goes_first_only_when_its_step_will_run() {
    // Password taken: Earwig first, its capture before b is built.
    let f = fixture();
    f.terminal(true);
    after_admin(&f, "ready");
    let out = f.ok(&["setup", "b", "earwig", "--no-pull"]);
    assert!(out.contains("earwig goes first"), "{out}");
    assert!(out.contains("==> [1/2] earwig"), "{out}");
    assert_eq!(ran_order(&f), "earwig\nb\n");
    let on = out.find("earwig: packet capture is on").unwrap();
    assert!(on < out.find("==> [2/2] b").unwrap(), "{out}");
    // The shell integration right after it, also before b is built; so
    // the last phase has nothing left and is not shown.
    let shell = out.find("earwig: added the earwig block").unwrap();
    assert!(
        on < shell && shell < out.find("==> [2/2] b").unwrap(),
        "{out}"
    );
    assert!(
        !out.contains("earwig: shell integration and packet capture"),
        "{out}"
    );
    assert_eq!(out.matches("packet capture is on").count(), 1, "{out}");

    // No step this run (--no-admin, no terminal): the usual order.
    for (args, terminal) in [
        (
            vec!["setup", "b", "earwig", "--no-pull", "--no-admin"],
            true,
        ),
        (vec!["setup", "b", "earwig", "--no-pull"], false),
    ] {
        let f = fixture();
        f.terminal(terminal);
        let out = f.ok(&args);
        assert!(!out.contains("earwig goes first"), "{out}");
        assert_eq!(ran_order(&f), "b\nearwig\n", "{out}");
    }
}

// ------------------------------------------- Earwig's own installer, under klug

/// Earwig's real installer (products/earwig/scripts/install.sh).
const EARWIG_INSTALL_SH: &str = include_str!("../../../products/earwig/scripts/install.sh");

/// The two lines Earwig's installer warns with, run by hand, when the shell
/// integration block is not this earwig's.
const STALE_WARNING: [&str; 2] = [
    "⚠ your shell integration is another earwig's, or an older one's:",
    "⚠     earwig install --shell-only   (refreshes it; klug runs it after this; the installer never edits your shell files)",
];

/// A fake earwig `version`, for the real installer: `--version`,
/// `shell-init zsh` (its check of the staged build), and the shell block as
/// ~/shell-block holding the version that wrote it (current only when it
/// is this one's). Capture is set up, so no administrator step is due.
fn versioned_earwig(version: &str) -> String {
    r##"#!/bin/sh
echo "$*" >> "$HOME/earwig-calls"
there=false; cur=false
if [ -f "$HOME/shell-block" ]; then there=true; fi
if [ "$(cat "$HOME/shell-block" 2>/dev/null)" = "VER" ]; then cur=true; fi
case "$*" in
    "--version") echo "earwig VER" ;;
    "shell-init zsh") echo "# earwig shell integration (zsh)" ;;
    "install --status --json")
        printf '{"schema": 1, "install": {"state": "ready", "summary": "set up", "facts": {}}, "shell": [{"shell": "zsh", "installed": %s, "current": %s}]}\n' "$there" "$cur" ;;
    "install --shell-only --status --json")
        printf '{"schema": 1, "installed": %s, "shell": [{"shell": "zsh", "installed": %s, "current": %s}]}\n' "$cur" "$there" "$cur"
        [ "$cur" = true ] ;;
    "install --shell-only")
        echo VER > "$HOME/shell-block"
        if [ "$there" = true ]; then echo "earwig: updated the earwig block in $HOME/.zshrc"
        else echo "earwig: added the earwig block to $HOME/.zshrc"; fi ;;
    *) echo "fake earwig: unexpected $*" >&2; exit 9 ;;
esac
"##
    .replace("VER", version)
}

/// The installer's knobs for a run in the fixture's HOME: the fake build
/// `version`, no signing, and a PATH that finds the installed earwig first
/// (nothing of the real home).
fn installer_vars(f: &Fixture, version: &str) -> Vec<(String, String)> {
    let home = f.home().display().to_string();
    vec![
        ("EARWIG_BIN".into(), format!("{home}/earwig-{version}")),
        ("BIN_DIR".into(), format!("{home}/bin")),
        ("EARWIG_SKIP_CODESIGN".into(), "1".into()),
        (
            "PATH".into(),
            format!("{home}/bin:/usr/bin:/bin:/usr/sbin:/sbin"),
        ),
    ]
}

/// The fixture with Earwig's real installer at 0.1.0, and fake earwig
/// builds 0.1.0 and 0.2.0 for it to install.
fn real_installer_fixture() -> Fixture {
    let mut f = Fixture::with_installer(
        &MANIFEST.replace("tag = \"v0.2.0\"", "tag = \"v0.1.0\""),
        &[("b", "2.0.0"), ("earwig", "0.1.0")],
        INSTALLER,
    );
    executable(
        &f.product("earwig").join("scripts/install.sh"),
        EARWIG_INSTALL_SH,
    );
    write(
        &f.product("earwig").join("Cargo.toml"),
        "[package]\nname = \"earwig\"\nversion = \"0.1.0\"\n",
    );
    f.commit("earwig's own installer");
    for v in ["0.1.0", "0.2.0"] {
        executable(&f.home().join(format!("earwig-{v}")), &versioned_earwig(v));
    }
    let sudo = f.root.join("fake-sudo");
    executable(&sudo, FAKE_SUDO);
    f.set_env(klug::admin::SUDO_ENV, sudo.to_str().unwrap());
    for (k, v) in installer_vars(&f, "0.1.0") {
        f.set_env(&k, &v);
    }
    f
}

/// Earwig 0.2.0 in the checkout, its build the fake 0.2.0.
fn earwig_020(f: &mut Fixture) {
    write(&f.product("earwig").join("VERSION"), "0.2.0");
    write(
        &f.product("earwig").join("Cargo.toml"),
        "[package]\nname = \"earwig\"\nversion = \"0.2.0\"\n",
    );
    let toml = std::fs::read_to_string(f.ctx.repo.join("klug.toml"))
        .unwrap()
        .replace("tag = \"v0.1.0\"", "tag = \"v0.2.0\"");
    f.manifest(&toml);
    f.commit("earwig 0.2.0");
    let bin = installer_vars(f, "0.2.0").remove(0).1;
    f.clear_env("EARWIG_BIN");
    f.set_env("EARWIG_BIN", &bin);
}

/// What Earwig's installer printed in the newest run that ran it (its log
/// holds what a terminal shows of it).
fn last_earwig_log(f: &Fixture) -> String {
    let logs = f.ctx.klug_home.join("logs");
    let newest = std::fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u64>().ok())
        .filter(|n| logs.join(n.to_string()).join("earwig.log").exists())
        .max()
        .expect("a run with Earwig's log");
    read(&logs.join(newest.to_string()).join("earwig.log"))
}

fn shell_block(f: &Fixture) -> String {
    read(&f.home().join("shell-block")).trim().to_string()
}

/// The owner's update of 2026-12-21 (Earwig 0.8.0 -> 0.9.0): the installer
/// warned that the shell integration was an older earwig's, then klug
/// refreshed it. Now the installer says nothing of it under klug, klug
/// refreshes it right after Earwig's install, and the run ends with it
/// current.
#[test]
fn an_update_that_upgrades_earwig_refreshes_its_older_shell_block_without_a_warning() {
    let mut f = real_installer_fixture();
    let out = f.ok(&["setup", "earwig", "--no-pull"]);
    assert_eq!(shell_block(&f), "0.1.0", "{out}");
    earwig_020(&mut f);
    let out = f.ok(&["update", "--no-pull"]);
    let log = last_earwig_log(&f);
    assert!(log.contains("installed "), "{log}");
    assert!(!log.contains("your shell integration"), "{log}");
    assert!(!log.contains('⚠'), "{log}");
    assert!(!out.contains("your shell integration"), "{out}");
    // Refreshed right after Earwig's install, before the run's status.
    let refreshed = format!(
        "  earwig: updated the earwig block in {}/.zshrc",
        f.home().display()
    );
    let at = out.find(&refreshed).unwrap_or_else(|| panic!("{out}"));
    assert!(out.find("ok: earwig 0.2.0").unwrap() < at, "{out}");
    assert!(at < out.find(". status").unwrap(), "{out}");
    assert_eq!(out.matches("updated the earwig block").count(), 1, "{out}");
    // Not again in the last phase, and nothing left for the owner.
    assert!(!out.contains("shell integration: already set up"), "{out}");
    assert!(!out.contains("needs you: earwig"), "{out}");
    assert_eq!(shell_block(&f), "0.2.0");
    assert_eq!(called(&f, "install --shell-only"), 2);
}

/// Run by hand, outside klug, Earwig's installer still warns of a block
/// from an older earwig, word for word (and under KLUG=1 it does not).
#[test]
fn earwigs_installer_run_by_hand_still_warns_of_an_older_shell_block() {
    let f = real_installer_fixture();
    write(&f.home().join("shell-block"), "0.0.9\n");
    let run = |klug: bool| {
        let mut c = std::process::Command::new(f.product("earwig").join("scripts/install.sh"));
        c.arg("--upgrade")
            .current_dir(f.product("earwig"))
            .env_remove("KLUG")
            .env_remove("KLUG_SCRATCH")
            .env("HOME", f.home())
            .env("KLUG_HOME", &f.ctx.klug_home)
            .envs(installer_vars(&f, "0.1.0"));
        if klug {
            c.env("KLUG", "1");
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{o:?}");
        // Its colours off, as a photo of the terminal reads.
        String::from_utf8_lossy(&o.stderr)
            .replace("\u{1b}[33m", "")
            .replace("\u{1b}[0m", "")
    };
    let by_hand = run(false);
    assert!(by_hand.contains(&STALE_WARNING.join("\n")), "{by_hand}");
    let under_klug = run(true);
    assert!(
        !under_klug.contains("your shell integration"),
        "{under_klug}"
    );
    // The installer never edits the block itself.
    assert_eq!(shell_block(&f), "0.0.9");
}

/// The shell integration left out on this machine, and a block from an
/// older earwig there: klug does not touch it, so the run says so and the
/// ending names it.
#[test]
fn an_older_shell_block_left_out_with_no_shell_is_named_in_the_ending() {
    let mut f = real_installer_fixture();
    write(&f.home().join("shell-block"), "0.0.9\n");
    f.ok(&["setup", "earwig", "--no-pull", "--no-shell"]);
    earwig_020(&mut f);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!last_earwig_log(&f).contains("your shell integration"));
    assert!(
        out.contains("  earwig: the shell integration block is another earwig's, or an older one's, and left out on this machine (--no-shell): `~/bin/earwig install --shell-only` refreshes it, `~/bin/earwig uninstall --shell-only` removes it"),
        "{out}"
    );
    assert!(
        out.contains(
            "needs you: earwig shell integration: an older block, left out here (--no-shell)"
        ),
        "{out}"
    );
    assert_eq!(called(&f, "install --shell-only"), 0);
    assert_eq!(shell_block(&f), "0.0.9");
}

// ---------------------------------------------------------------- the precheck

/// A fake Rust toolchain at `version` first on the installers' PATH (with
/// rustup's proxy beside it when `rustup`): cargo and rustc note each call
/// in ~/rust-calls. Returns its folder.
fn fake_rust(f: &mut Fixture, version: &str, rustup: bool) -> PathBuf {
    let bin = f.root.join("rustbin");
    for tool in ["cargo", "rustc"] {
        executable(
            &bin.join(tool),
            &format!(
                "#!/bin/sh\necho \"{tool} $*\" >> \"$HOME/rust-calls\"\necho '{tool} {version} (abc 2026-11-26)'\n"
            ),
        );
    }
    if rustup {
        executable(&bin.join("rustup"), "#!/bin/sh\nexit 0\n");
    }
    // A pkg-config that knows no package, ahead of any real one.
    executable(
        &bin.join("pkg-config"),
        "#!/bin/sh\necho \"pkg-config $*\" >> \"$HOME/rust-calls\"\nexit 1\n",
    );
    f.clear_env("PATH");
    f.set_env("PATH", &format!("{}:/usr/bin:/bin", bin.display()));
    bin
}

/// Earwig's checkout declares the Rust it needs, as products/earwig does.
fn earwig_needs_rust(f: &Fixture, version: &str) {
    write(
        &f.product("earwig").join("Cargo.toml"),
        &format!(
            "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.2.0\"\nrust-version = \"{version}\"\n"
        ),
    );
    f.commit("earwig declares its rust-version");
}

/// The owner's Linux box (2026-12-21): `./klug setup earwig` built for a
/// while, then cargo refused (`earwig@0.9.0 requires rustc 1.100`, the box
/// had rustup's 1.99.1). Now the plan phase says so before any password or
/// build, leaves Earwig out, and the rest installs.
#[test]
fn a_too_old_rustc_leaves_earwig_out_at_the_start_and_the_rest_installs() {
    let mut f = fixture();
    earwig_needs_rust(&f, "1.100");
    let bin = fake_rust(&mut f, "1.99.1", true);
    // Capture off at a terminal: without the precheck, the start asks.
    f.terminal(true);
    after_admin(&f, "ready");
    let (code, out) = f.klug(&["setup", "b", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    let block = [
        "  ⚠ precheck: earwig left out of this run, before anything is built; the others go on:"
            .to_string(),
        format!(
            "    earwig: needs rustc 1.100 or newer; the build here would use {}/rustc 1.99.1",
            bin.display()
        ),
        "      fix: rustup update stable".to_string(),
    ]
    .join("\n");
    let at = out.find(&block).unwrap_or_else(|| panic!("{out}"));
    assert!(out.find("== 2. the plan").unwrap() < at, "{out}");
    assert!(at < out.find(". install and upgrade").unwrap(), "{out}");
    // No password, no sudo, no build of Earwig; b installed.
    assert!(!out.contains(START), "{out}");
    assert_eq!(sudo_calls(&f), "");
    assert!(!f.ran("earwig"), "{out}");
    assert!(f.ran("b"), "{out}");
    let calls = read(&f.home().join("rust-calls"));
    assert!(!calls.contains("cargo"), "{calls}");
    // The ending repeats the one thing to do.
    let end = &out[out.find(": the end").unwrap()..];
    assert!(end.contains("earwig   not run: the precheck"), "{end}");
    assert!(
        end.contains("needs you: earwig: needs rustc 1.100 or newer; the build here would use"),
        "{end}"
    );
    assert_eq!(end.matches("needs rustc 1.100").count(), 1, "{end}");
    assert!(end.contains("next: rustup update stable"), "{end}");
    // `klug check` says the same.
    let (code, check) = f.klug(&["check"]);
    assert_eq!(code, 1, "{check}");
    assert!(
        check.contains("earwig: needs rustc 1.100 or newer"),
        "{check}"
    );
    assert!(check.contains("fix: rustup update stable"), "{check}");
    // `klug install` runs the same precheck.
    let (code, out) = f.klug(&["install", "earwig"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("⚠ precheck: earwig left out"), "{out}");
    assert!(!f.ran("earwig") && !out.contains(START), "{out}");

    // A distribution's rustc (no rustup beside it): its own fix.
    let _ = std::fs::remove_file(bin.join("rustup"));
    let (_, out) = f.klug(&["update", "--no-pull"]);
    assert!(
        out.contains("is the system's, not rustup's: `brew upgrade rust` if that brings 1.100, else install rustup (https://rustup.rs) and put ~/.cargo/bin first on PATH"),
        "{out}"
    );

    // Updated: nothing more is said, and Earwig installs.
    fake_rust(&mut f, "1.100.0", true);
    let out = f.ok(&["update", "--no-pull"]);
    assert!(!out.contains("precheck"), "{out}");
    assert!(f.ran("earwig"), "{out}");
    assert!(!out.contains("needs you: earwig: needs rustc"), "{out}");
}

/// Earwig's Linux build needs libpcap's headers and its capture helper
/// setcap; the owner had to know to `pacman -S` them. Now the precheck
/// names the packages for this machine's package manager, before any
/// password or build.
#[test]
fn on_linux_missing_libpcap_leaves_earwig_out_with_the_install_command() {
    let mut f = linux_fixture();
    let needs = r#"default_selected = false
needs = [
    { os = "linux", what = "libpcap's headers (the build links it)", pkg_config = "libpcap", files = ["~/sys/pcap.h"], pacman = "libpcap", apt = "libpcap-dev", dnf = "libpcap-devel" },
    { os = "linux", what = "setcap (libcap; packet capture's helper)", commands = ["klug-test-setcap"], files = ["~/sys/setcap"], pacman = "libcap", apt = "libcap2-bin", dnf = "libcap" },
    { os = "macos", what = "nothing on Linux", files = ["~/never-there"] },
]"#;
    let toml = std::fs::read_to_string(f.ctx.repo.join("klug.toml"))
        .unwrap()
        .replace("default_selected = false", needs);
    f.manifest(&toml);
    f.commit("earwig's needs");
    fake_rust(&mut f, "1.100.0", true);
    let release = f.home().join("os-release");
    write(&release, "NAME=\"Arch Linux\"\nID=arch\n");
    f.set_env(klug::precheck::OS_RELEASE_ENV, release.to_str().unwrap());
    f.terminal(true);
    let (code, out) = f.klug(&["setup", "b", "earwig", "--no-pull"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("    earwig: missing on this machine: libpcap's headers (the build links it), setcap (libcap; packet capture's helper)\n      fix: sudo pacman -S --needed libpcap libcap"),
        "{out}"
    );
    assert!(!out.contains("nothing on Linux"), "{out}");
    assert!(!out.contains(START), "{out}");
    assert_eq!(sudo_calls(&f), "");
    assert!(!f.ran("earwig") && f.ran("b"), "{out}");
    assert!(
        out.contains("next: sudo pacman -S --needed libpcap libcap"),
        "{out}"
    );
    // Debian's names on Ubuntu.
    write(&release, "ID=ubuntu\nID_LIKE=debian\n");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        out.contains("fix: sudo apt install libpcap-dev libcap2-bin"),
        "{out}"
    );
    // One there, one missing: only the missing one.
    write(&f.home().join("sys/pcap.h"), "");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        out.contains("earwig: missing on this machine: setcap (libcap; packet capture's helper)\n      fix: sudo apt install libcap2-bin"),
        "{out}"
    );
    // Both there: no extra output, Earwig installs.
    write(&f.home().join("sys/setcap"), "");
    let out = f.ok(&["update", "--no-pull"]);
    assert!(
        !out.contains("precheck") && !out.contains("missing on"),
        "{out}"
    );
    assert!(f.ran("earwig"), "{out}");
}

/// Everything there: the precheck says nothing at all.
#[test]
fn with_everything_there_the_precheck_says_nothing() {
    let mut f = fixture();
    earwig_needs_rust(&f, "1.100");
    fake_rust(&mut f, "1.100.0", true);
    let out = f.ok(&["setup", "b", "earwig", "--no-pull"]);
    assert!(!out.contains("precheck"), "{out}");
    assert!(!out.contains('⚠'), "{out}");
    assert!(f.ran("earwig") && f.ran("b"), "{out}");
    // Only rustc was asked, in Earwig's folder; cargo never ran.
    let calls = read(&f.home().join("rust-calls"));
    assert!(calls.lines().all(|l| l == "rustc --version"), "{calls}");
}
