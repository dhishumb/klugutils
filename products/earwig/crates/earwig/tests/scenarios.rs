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
//!   not write itself;
//! - `earwig` typed in a terminal gives the prompt back at once and its
//!   window lives on in its own session (the test stand-in, no window on
//!   the screen); `--foreground` and a start with no terminal keep it
//!   attached; a window that cannot open still says so in the terminal.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Instant;

use klug_scenario::{Scratch, ScratchOptions, TermOptions, libc, ms, procs, secs};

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

// 0.1.0 was macOS only, and so is its folder's move (`datadir.rs`).
#[test]
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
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
    // Only macOS has an old folder to move (0.1.0 was macOS only).
    if cfg!(target_os = "macos") {
        assert!(text(&o.stderr).contains("not moved"), "{}", text(&o.stderr));
    }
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

/// The test stand-in's pid, from the text it says it with (`earwig:
/// test stand-in for the window (pid N)`), wherever that went.
fn stand_in_pid(text: &str) -> Option<u32> {
    let rest = text.split("stand-in for the window (pid ").nth(1)?;
    rest.split(')').next()?.trim().parse().ok()
}

/// Kills the window process a scenario started (by its exact pid) if the
/// scenario ends before it does.
struct Reap(Option<u32>);

impl Drop for Reap {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            procs::signal(pid, libc::SIGKILL);
            procs::gone_within(pid, secs(5));
        }
    }
}

/// A terminal wide enough that no line of earwig's wraps.
fn wide() -> TermOptions {
    TermOptions {
        rows: 24,
        cols: 400,
        ..TermOptions::default()
    }
}

/// A shell in a terminal running `earwig <args>` as one typing it would,
/// then saying `prompt back: <status>` and waiting.
const TYPED: &str = "\"$0\" \"$@\"; echo \"prompt back: $?\"; exec sleep 30";

/// The reported bug (2026-12-19): `earwig` typed in a terminal held it
/// until the window closed. It must give the prompt back at once, exit 0,
/// and leave the window in its own session and process group, writing to
/// its log in earwig's folder instead of the terminal, so a hang-up of
/// the terminal's process group (Ctrl-C, closing the terminal) leaves it
/// running. The window is the test stand-in: nothing opens on the screen.
#[test]
fn earwig_in_a_terminal_gives_the_prompt_back_and_the_window_lives_on() {
    let mut s = scratch("detach");
    s.set_env("EARWIG_TEST_NO_WINDOW", "1");
    let log = s.path("klug/data/earwig/window.log");
    let started = Instant::now();
    let term = s.term(
        Path::new("/bin/sh"),
        &["-c", TYPED, BIN],
        &s.path("home"),
        &wide(),
    );
    let back = term.try_wait_until(secs(5), |shot| shot.contains("prompt back:"));
    let took = started.elapsed();
    // Found wherever it said it (the log; the terminal before the fix),
    // so it is reaped either way.
    let mut window = None;
    klug_scenario::poll_until(secs(5), || {
        let said = std::fs::read_to_string(&log).unwrap_or_default() + &term.shot().text();
        window = stand_in_pid(&said);
        window.is_some()
    });
    let mut reap = Reap(window);
    assert!(
        back,
        "{}",
        term.failure("`earwig` held the terminal: no prompt within 5 s")
    );
    let window = window.expect("the window process said its pid");
    let screen = term.shot().text();
    assert!(screen.contains("prompt back: 0"), "{screen}");
    assert!(took < secs(5), "took {took:?}");
    assert!(
        screen.contains("runs on its own") && screen.contains(&log.display().to_string()),
        "the terminal says where the window's output goes: {screen}"
    );
    assert!(
        !screen.contains("test stand-in"),
        "the window's output went to the terminal: {screen}"
    );
    assert!(procs::alive(window), "the window is gone: {screen}");

    // Its own session and process group, not the shell's.
    let shell = term.pid().expect("the shell's pid");
    // SAFETY: getsid only reads the kernel's table.
    let sid = |p: u32| unsafe { libc::getsid(p as libc::pid_t) };
    assert_ne!(sid(window), sid(shell), "same session as the terminal");
    assert_eq!(sid(window), window as libc::pid_t, "leads its own session");
    let group = procs::pgid_of(shell).expect("the shell's group");
    assert_ne!(
        procs::pgid_of(window),
        Some(group),
        "same group as the shell"
    );

    // The terminal hangs up: the shell's group gets SIGHUP and the
    // terminal closes. The window stays.
    procs::signal_group(group, libc::SIGHUP);
    drop(term);
    assert!(
        !klug_scenario::poll_until(ms(800), || !procs::alive(window)),
        "the hang-up took the window down"
    );
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(said.contains("test stand-in for the window"), "{said}");

    // Ending it ends it, and nothing is left.
    procs::signal(window, libc::SIGTERM);
    assert!(procs::gone_within(window, secs(5)), "the window stayed");
    reap.0 = None;
    s.finish();
}

/// A window that cannot open (no display) still says why in the
/// terminal, with a non-zero exit: the detached start does not hide it.
#[test]
fn a_window_that_cannot_open_says_so_in_the_terminal() {
    let mut s = scratch("detach-fail");
    s.set_env("EARWIG_TEST_NO_WINDOW", "fail");
    let term = s.term(
        Path::new("/bin/sh"),
        &["-c", TYPED, BIN],
        &s.path("home"),
        &wide(),
    );
    term.wait_text("prompt back:", secs(5));
    let screen = term.shot().text();
    assert!(screen.contains("prompt back: 1"), "{screen}");
    assert!(screen.contains("no display (test stand-in)"), "{screen}");
    drop(term);
    s.finish();
}

/// `--foreground` keeps today's behaviour: the window holds the terminal
/// and writes to it. So does a start with no terminal (scripts, tests,
/// launchers that read its output).
#[test]
fn foreground_and_no_terminal_keep_the_window_attached() {
    let mut s = scratch("foreground");
    s.set_env("EARWIG_TEST_NO_WINDOW", "1");
    let term = s.term(
        Path::new("/bin/sh"),
        &["-c", TYPED, BIN, "--foreground"],
        &s.path("home"),
        &wide(),
    );
    term.wait_text("stand-in for the window", secs(5));
    let window = stand_in_pid(&term.shot().text()).expect("pid on the terminal");
    let reap = Reap(Some(window));
    assert!(
        !term.try_wait_until(ms(800), |shot| shot.contains("prompt back:")),
        "{}",
        term.failure("--foreground gave the prompt back")
    );
    drop(reap);
    term.wait_text("prompt back:", secs(5));
    drop(term);

    // No terminal: in the foreground, its output on its own stderr.
    let mut child = s
        .std_command(Path::new(BIN), &[], &s.path("home"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reap = Reap(Some(child.id()));
    std::thread::sleep(ms(800));
    assert!(
        child.try_wait().unwrap().is_none(),
        "with no terminal earwig left the foreground"
    );
    procs::signal(child.id(), libc::SIGTERM);
    // Reaped here: its pid is no longer ours to signal.
    reap.0 = None;
    child.wait().unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert!(err.contains("stand-in for the window"), "{err}");
    s.finish();
}

/// `earwig open FOLDER` on a folder that does not exist: a plain message,
/// a non-zero exit, no window (not even the test stand-in) and nothing
/// created. On a folder that exists, the window starts (the stand-in).
#[test]
fn earwig_open_a_missing_folder_opens_nothing() {
    let mut s = scratch("open-missing");
    s.set_env("EARWIG_TEST_NO_WINDOW", "1");
    let missing = s.path("home/src/no-such-project");
    let o = earwig(&s, &["open", missing.to_str().unwrap()]);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.contains("no-such-project: no such folder or file (nothing was opened)"),
        "{err}"
    );
    assert!(!err.contains("stand-in"), "a window started: {err}");
    assert!(!missing.exists() && !s.path("home/src").exists());
    assert!(!s.path("klug/data/earwig/window.log").exists());

    // A folder that exists: the window starts (in the foreground, no
    // terminal), and is ended here.
    let project = s.path("home/src/api");
    std::fs::create_dir_all(&project).unwrap();
    let mut child = s
        .std_command(
            Path::new(BIN),
            &["open", project.to_str().unwrap()],
            &s.path("home"),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reap = Reap(Some(child.id()));
    std::thread::sleep(ms(800));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the window did not start"
    );
    procs::signal(child.id(), libc::SIGTERM);
    // Reaped here: its pid is no longer ours to signal.
    reap.0 = None;
    child.wait().unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert!(err.contains("stand-in for the window"), "{err}");
    assert_eq!(
        std::fs::read_dir(&project).unwrap().count(),
        0,
        "the project got a file"
    );
    s.finish();
}
