//! Scenarios on klugutils' `shared/klug-scenario`: the real `earwig`
//! binary in one scratch folder (`home/`, `klug/`, `bin/`), its
//! environment an allowlist pointing there, every call time-capped, and
//! nothing left running. Nothing of yours is read or written.
//!
//! - 0.1.0's folder moves into `$KLUG_HOME/data/earwig` on the first
//!   start, the CA byte for byte, once;
//! - a broken environment (no home, `KLUG_HOME` a file, an unwritable
//!   data folder) never makes earwig panic or lose the old folder;
//! - the shell integration block never breaks a shell: with earwig
//!   working, replaced by something else, failing loudly, or removed, a
//!   shell starts, prints nothing of earwig's, and runs nothing it did
//!   not write itself.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Output;

use klug_scenario::{Scratch, ScratchOptions, secs};

const BIN: &str = env!("CARGO_BIN_EXE_earwig");

const OPTS: ScratchOptions = ScratchOptions {
    prefix: "esc",
    env_prefix: "EARWIG_SCENARIO",
    longest_socket: "klug/data/earwig/shared-proxy.state",
};

fn scratch(name: &str) -> Scratch {
    let mut s = Scratch::new(&OPTS, name);
    s.set_env("ZDOTDIR", &s.path("home").display().to_string());
    s
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `earwig <args>` in the folder, capped at 20 s; never a panic.
fn earwig(s: &Scratch, args: &[&str]) -> Output {
    let o = s.run(Path::new(BIN), args, None, secs(20));
    let err = text(&o.stderr);
    assert!(
        !err.contains("panicked") && o.status.code() != Some(101),
        "[{}] earwig {args:?} panicked: {err}",
        s.name
    );
    o
}

/// 0.1.0's folder in the scratch home, as the home Mac has it.
fn old_folder(s: &Scratch) -> PathBuf {
    let old = s.path("home/Library/Application Support/earwig");
    s.write(
        "home/Library/Application Support/earwig/window.json",
        "{\"shell_proxy\":false,\"name_projects_by\":\"folder\"}",
    );
    s.write(
        "home/Library/Application Support/earwig/helpers/0.1.0-abc/python/sitecustomize.py",
        "# old\n",
    );
    s.write(
        "home/Library/Application Support/earwig/ca/earwig-ca-key.pem",
        "KEY\n",
    );
    s.write(
        "home/Library/Application Support/earwig/ca/earwig-ca.pem",
        "CERT\n",
    );
    klug_scenario::scratch::set_mode(&old.join("ca/earwig-ca-key.pem"), 0o600);
    klug_scenario::scratch::set_mode(&old.join("ca"), 0o700);
    old
}

#[test]
fn the_old_folder_moves_on_first_start_and_its_ca_is_the_same() {
    let s = scratch("move");
    let old = old_folder(&s);
    let new = s.path("klug/data/earwig");
    let o = earwig(&s, &["proxy", "status"]);
    // Nothing kept or failed: nothing said about the move.
    assert!(
        !text(&o.stderr).contains("moved its files"),
        "{}",
        text(&o.stderr)
    );
    assert!(!old.exists(), "the old folder is gone once empty");
    assert_eq!(
        std::fs::read_to_string(new.join("ca/earwig-ca-key.pem")).unwrap(),
        "KEY\n"
    );
    assert_eq!(
        std::fs::read_to_string(new.join("ca/earwig-ca.pem")).unwrap(),
        "CERT\n"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&new.join("ca/earwig-ca-key.pem")), 0o600);
    assert_eq!(mode(&new), 0o700);
    assert!(new.join("window.json").is_file());
    assert!(new.join(".moved-from-0.1").is_file());
    // Once: an old folder made again later is left alone.
    old_folder(&s);
    earwig(&s, &["proxy", "status"]);
    assert!(old.join("ca/earwig-ca-key.pem").exists());
    s.finish();
}

#[test]
fn both_folders_keep_the_new_ones_and_say_so_once() {
    let s = scratch("both");
    let old = old_folder(&s);
    s.write("klug/data/earwig/ca/earwig-ca-key.pem", "NEWKEY\n");
    let o = earwig(&s, &["proxy", "status"]);
    let err = text(&o.stderr);
    assert!(
        err.contains("kept in the old folder") && err.contains("ca"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(old.join("ca/earwig-ca-key.pem")).unwrap(),
        "KEY\n"
    );
    assert_eq!(
        std::fs::read_to_string(s.path("klug/data/earwig/ca/earwig-ca-key.pem")).unwrap(),
        "NEWKEY\n"
    );
    // Said once, not at every start.
    let o = earwig(&s, &["proxy", "status"]);
    assert!(!text(&o.stderr).contains("kept in the old folder"));
    s.finish();
}

#[test]
fn a_broken_environment_never_panics_or_loses_the_old_folder() {
    // No home at all.
    let mut s = scratch("no-home");
    s.remove_env("HOME");
    s.remove_env("KLUG_HOME");
    s.remove_env("ZDOTDIR");
    earwig(&s, &["proxy", "status"]);
    earwig(&s, &["install", "--status", "--json"]);
    s.finish();

    // KLUG_HOME is a file.
    let mut s = scratch("klug-home-file");
    let f = s.write("not-a-dir", "x");
    s.set_env("KLUG_HOME", &f.display().to_string());
    let old = old_folder(&s);
    earwig(&s, &["proxy", "status"]);
    earwig(&s, &["install", "--status", "--json"]);
    assert!(old.join("ca/earwig-ca-key.pem").exists());
    assert!(old.join("window.json").exists());
    s.finish();

    // The data folder cannot be made (KLUG_HOME read-only).
    let s = scratch("read-only");
    let old = old_folder(&s);
    klug_scenario::scratch::set_mode(&s.path("klug"), 0o500);
    let o = earwig(&s, &["proxy", "status"]);
    klug_scenario::scratch::set_mode(&s.path("klug"), 0o700);
    assert!(text(&o.stderr).contains("not moved"), "{}", text(&o.stderr));
    assert!(old.join("ca/earwig-ca-key.pem").exists());
    s.finish();
}

/// `zsh -f` sourcing the rc file and printing `ok`: what a new shell
/// does, without the user's other dotfiles.
fn shell(s: &Scratch, after: &str) -> Output {
    let rc = s.path("home/.zshrc");
    let script = format!("source '{}'; {after}", rc.display());
    s.run(
        Path::new("/bin/zsh"),
        &["-f", "-c", &script],
        None,
        secs(20),
    )
}

#[test]
fn the_shell_block_never_breaks_a_shell() {
    let mut s = scratch("shell-block");
    s.set_env("SHELL", "/bin/zsh");
    // earwig on the scratch PATH, as ~/.local/bin/earwig would be.
    let link = s.path("bin/earwig");
    std::os::unix::fs::symlink(BIN, &link).unwrap();
    let o = s.run(&link, &["install", "--shell-only"], None, secs(20));
    assert!(o.status.success(), "{}", text(&o.stderr));
    let rc = std::fs::read_to_string(s.path("home/.zshrc")).unwrap();
    assert!(rc.contains("# >>> earwig shell integration >>>"), "{rc}");

    // Working: the shell code is loaded, nothing on stderr.
    let o = shell(&s, "whence -w earwig-proxy >/dev/null && echo ok");
    assert_eq!(text(&o.stdout), "ok\n", "{}", text(&o.stderr));
    assert_eq!(text(&o.stderr), "");

    let check = |s: &Scratch, what: &str| {
        let o = shell(s, "echo ok");
        assert!(o.status.success(), "{what}: {}", text(&o.stderr));
        assert_eq!(text(&o.stdout), "ok\n", "{what}");
        assert_eq!(text(&o.stderr), "", "{what}");
        assert!(
            !s.path("home/pwned").exists(),
            "{what}: ran what it printed"
        );
    };
    // Replaced by something that prints commands: none of it runs.
    std::fs::remove_file(&link).unwrap();
    s.install(
        "earwig",
        "#!/bin/sh\necho \"touch '$HOME/pwned'\"\necho 'echo HELLO'\nexit 0\n",
    );
    check(&s, "replaced");
    // Failing loudly: nothing shown.
    s.install(
        "earwig",
        "#!/bin/sh\necho 'earwig: something is badly wrong' >&2\nexit 3\n",
    );
    check(&s, "failing");
    // A binary that will not run (not executable as a program).
    s.write_exe("bin/earwig", "\u{7f}ELF garbage");
    check(&s, "garbage");
    // Uninstalled: the block does nothing.
    std::fs::remove_file(s.path("bin/earwig")).unwrap();
    check(&s, "removed");
    s.finish();
}
