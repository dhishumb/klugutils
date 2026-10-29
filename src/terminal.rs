//! Open a command in a terminal window (3.6.0, decision 5 of the
//! containers plan). Used by the Containers source for `exec -it … sh`,
//! `logs -f` and `podman machine ssh`.
//!
//! Config `terminal`: `auto` (default) picks the first installed of
//! Plyterm, Ghostty, kitty, Terminal.app; or one of `plyterm`, `ghostty`,
//! `kitty`, `terminal`. Recipes:
//!
//! - Plyterm (the user's own, driven through its `ply` CLI): a session
//!   named `pluck-<slug of title>`. A session left over from an earlier
//!   open is deleted first (and any window still showing it closed), so
//!   the command never types into a running shell. The window is opened
//!   through `Plyterm.app` (`open -na Plyterm.app --args attach <s>`, as
//!   `ply attach` itself does from a terminal; `ply attach` run without a
//!   terminal would run the window in-process and block), else a detached
//!   `ply attach <s>`. Once `ply ls` lists the session (polled every
//!   100 ms, up to 3 s), `/bin/sh <script>` is typed in with `ply send`.
//!   A shell that is still starting can throw typed text away, so the line
//!   is typed again (at 0, 0.5, 1, 1.5, 2.5 … 10 s) until the script
//!   starts, which it shows by deleting itself (up to 12 s). The script
//!   then waits for a `go` file, written once the typing has stopped, and
//!   flushes the terminal's input so the extra copies never reach the
//!   command; runs the command under a no-op INT trap (Ctrl+c ends the
//!   command, not the script); then closes the window and deletes the
//!   session: a dead last pane does not close a Plyterm window, so `exec
//!   <command>` alone would leave an empty window behind. The typed line
//!   is short because a terminal's input queue holds about 1 KiB while the
//!   shell is not reading, and text past that is lost.
//! - Ghostty: `open -na Ghostty.app --args -e <argv…>`.
//! - kitty: `open -na kitty.app --args <argv…>`.
//! - Terminal.app: `osascript`, `do script "<quoted argv>"`, `activate`.
//!
//! With `hold` (3.7.0, Kludge's HTTP send, index and login) the command
//! runs under `/bin/sh -c HOLD_SCRIPT`, which prints `[exit N] press Enter
//! to close` and waits, so its output can be read.
//!
//! Arguments are POSIX shell-quoted wherever a shell sees them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plyterm,
    Ghostty,
    Kitty,
    Terminal,
}

impl Kind {
    /// `auto`'s order.
    pub const ALL: [Kind; 4] = [Kind::Plyterm, Kind::Ghostty, Kind::Kitty, Kind::Terminal];

    /// The value config.json uses.
    pub fn config_name(self) -> &'static str {
        match self {
            Kind::Plyterm => "plyterm",
            Kind::Ghostty => "ghostty",
            Kind::Kitty => "kitty",
            Kind::Terminal => "terminal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Plyterm => "Plyterm",
            Kind::Ghostty => "Ghostty",
            Kind::Kitty => "kitty",
            Kind::Terminal => "Terminal",
        }
    }

    pub fn from_config(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.config_name() == s)
    }
}

/// The config values `terminal` accepts.
pub const CONFIG_VALUES: [&str; 5] = ["auto", "plyterm", "ghostty", "kitty", "terminal"];

/// Where each terminal lives on this machine (None: not installed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    /// The `ply` CLI; Plyterm counts as installed when it is found.
    pub ply: Option<PathBuf>,
    /// `Plyterm.app`, opened for a proper app window when present.
    pub plyterm_app: Option<PathBuf>,
    pub ghostty: Option<PathBuf>,
    pub kitty: Option<PathBuf>,
    pub terminal: Option<PathBuf>,
}

impl Installed {
    pub fn has(&self, k: Kind) -> bool {
        match k {
            Kind::Plyterm => self.ply.is_some(),
            Kind::Ghostty => self.ghostty.is_some(),
            Kind::Kitty => self.kitty.is_some(),
            Kind::Terminal => self.terminal.is_some(),
        }
    }

    /// Look on disk (a few `stat`s; done per open, so a terminal
    /// installed while the daemon runs is picked up).
    pub fn detect() -> Installed {
        if !cfg!(target_os = "macos") {
            return Installed::default();
        }
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let app = |name: &str| -> Option<PathBuf> {
            let mut c = vec![PathBuf::from("/Applications").join(name)];
            if let Some(h) = &home {
                c.push(h.join("Applications").join(name));
            }
            c.into_iter().find(|p| p.is_dir())
        };
        let mut ply_dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        if let Some(h) = &home {
            ply_dirs.push(h.join(".local/bin"));
        }
        ply_dirs.push("/opt/homebrew/bin".into());
        ply_dirs.push("/usr/local/bin".into());
        Installed {
            ply: ply_dirs
                .into_iter()
                .map(|d| d.join("ply"))
                .find(|p| command::is_executable(p)),
            plyterm_app: app("Plyterm.app"),
            ghostty: app("Ghostty.app"),
            kitty: app("kitty.app"),
            terminal: [
                "/System/Applications/Utilities/Terminal.app",
                "/Applications/Utilities/Terminal.app",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_dir()),
        }
    }
}

/// The terminal `pref` (a config value) names, if it is installed;
/// `auto` (or anything unknown): the first installed in `Kind::ALL` order.
pub fn choose(pref: &str, inst: &Installed) -> Result<Kind, String> {
    match Kind::from_config(pref.trim()) {
        Some(k) if inst.has(k) => Ok(k),
        Some(k) => Err(format!("{} is not installed", k.label())),
        None => Kind::ALL
            .into_iter()
            .find(|k| inst.has(*k))
            .ok_or_else(|| "no terminal found (Plyterm, Ghostty, kitty or Terminal)".into()),
    }
}

/// The terminal config `terminal` picks, with what was found on disk.
/// Cheap; the panel calls it before hiding so a failure can go to the
/// footer.
pub fn resolve(pref: &str) -> Result<(Kind, Installed), String> {
    let inst = Installed::detect();
    choose(pref, &inst).map(|k| (k, inst))
}

/// `s` as one POSIX shell word: unchanged when it is only safe
/// characters, else in single quotes (a `'` inside becomes `'\''`).
pub fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// `argv` as a shell command line.
pub fn shell_line(argv: &[String]) -> String {
    argv.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `pluck-<slug>`: lowercase letters and digits, everything else one `-`.
pub fn session_name(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
    format!("pluck-{}", if slug.is_empty() { "run" } else { slug })
}

/// The session names `ply ls` prints (`* name` marks attached ones).
pub fn parse_ply_ls(out: &str) -> Vec<String> {
    out.lines()
        .map(|l| l.trim().trim_start_matches('*').trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `s` as an AppleScript string literal.
fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', r"\\").replace('"', "\\\""))
}

/// What `pkill -f` matches for a Plyterm window on `session`.
fn window_pattern(session: &str) -> String {
    format!("ply attach {session}$")
}

/// The script a Plyterm session runs (`sh <script>`, typed in). It
/// deletes itself first, which tells `open_plyterm` it started and makes
/// any later copy of the typed line fail harmlessly; waits (up to 5 s) for
/// `go`, which `open_plyterm` writes once it has stopped typing; then
/// throws away whatever is still queued on the terminal (the extra copies
/// typed while the shell was starting, which the command would otherwise
/// read as its input), clears the echo, runs the command, closes the
/// window and deletes the session. The no-op INT trap: Ctrl+c still stops
/// the command (a trapped signal is reset to the default in the child),
/// but `sh` goes on to the tail.
fn plyterm_script(ply: &Path, session: &str, script: &Path, go: &Path, argv: &[String]) -> String {
    let script = shell_quote(&script.to_string_lossy());
    let go = shell_quote(&go.to_string_lossy());
    format!(
        "rm -f {script}\n\
         i=0; while [ ! -e {go} ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i + 1)); done\n\
         rm -f {go}\n\
         [ -x /usr/bin/perl ] && /usr/bin/perl -MPOSIX -e 'POSIX::tcflush(0, POSIX::TCIFLUSH)' 2>/dev/null\n\
         clear\n\
         trap : INT\n\
         {}\n\
         /usr/bin/pkill -f {}\n\
         {} delete {} >/dev/null 2>&1\n",
        shell_line(argv),
        shell_quote(&window_pattern(session)),
        shell_quote(&ply.to_string_lossy()),
        session
    )
}

/// What is typed into the session: run the script (a leading space keeps
/// it out of a history that ignores such lines). Kept short: a terminal's
/// input queue holds about 1 KiB while the shell is not reading, and text
/// past that is dropped.
fn typed_line(script: &Path) -> String {
    format!(" /bin/sh {}", shell_quote(&script.to_string_lossy()))
}

const QUICK: Duration = Duration::from_secs(3);
/// How long Plyterm gets to list the new session.
const PLYTERM_READY: Duration = Duration::from_secs(3);
/// How long the session's shell gets to run the typed line (the user's zsh
/// takes 4–5 s to start; once 9.7 s was seen).
const SHELL_READY: Duration = Duration::from_secs(12);
/// When the line is typed again, from the first time: a shell that is
/// starting can throw typed text away. Ten copies of a ~80-byte line stay
/// under the input queue's 1 KiB; the copies are flushed by the script.
const RETYPE_AT_MS: [u64; 10] = [0, 500, 1000, 1500, 2500, 3500, 5000, 6500, 8000, 10000];

/// Open `argv` in the `kind` terminal (from `resolve`), titled after
/// `title`. Blocking (Plyterm takes a few hundred ms); run it on a
/// thread. Returns where it opened, for the log.
/// The tail `hold` adds after the command: the exit status, then a wait
/// for Enter, so a command's output can be read before the window closes.
pub const HOLD_SCRIPT: &str =
    "\"$@\"; s=$?; printf '\\n[exit %d] press Enter to close' \"$s\"; read _ignored";

/// `argv` under `/bin/sh -c HOLD_SCRIPT`: run it, then print `[exit N]
/// press Enter to close` and wait.
pub fn held(argv: &[String]) -> Vec<String> {
    let mut v = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        HOLD_SCRIPT.to_string(),
        "pluck-hold".to_string(),
    ];
    v.extend(argv.iter().cloned());
    v
}

/// Open `argv` in a terminal window of `kind`; with `hold` the window
/// stays until Enter after the command ends (`held`).
pub fn open(
    kind: Kind,
    inst: &Installed,
    title: &str,
    argv: &[String],
    hold: bool,
) -> Result<String, String> {
    let held_argv;
    let argv = if hold {
        held_argv = held(argv);
        &held_argv[..]
    } else {
        argv
    };
    let open_app = |app: &Option<PathBuf>, args: &[&str]| -> Result<(), String> {
        let app = app.as_ref().ok_or("not installed")?;
        let app = app.to_string_lossy();
        let mut all = vec!["-na", app.as_ref(), "--args"];
        all.extend_from_slice(args);
        command::run(Path::new("/usr/bin/open"), &all, QUICK)
            .map(|_| ())
            .map_err(|e| format!("open {app}: {e}"))
    };
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    match kind {
        Kind::Plyterm => {
            let ply = inst.ply.as_deref().ok_or("Plyterm is not installed")?;
            let session = open_plyterm(ply, inst.plyterm_app.as_deref(), title, argv)?;
            Ok(format!("Plyterm (session {session})"))
        }
        Kind::Ghostty => {
            let mut a = vec!["-e"];
            a.extend_from_slice(&args);
            open_app(&inst.ghostty, &a).map(|_| "Ghostty".to_string())
        }
        Kind::Kitty => open_app(&inst.kitty, &args).map(|_| "kitty".to_string()),
        Kind::Terminal => {
            let script = format!(
                "tell application \"Terminal\" to do script {}",
                applescript_string(&shell_line(argv))
            );
            command::run(
                Path::new("/usr/bin/osascript"),
                &[
                    "-e",
                    &script,
                    "-e",
                    "tell application \"Terminal\" to activate",
                ],
                Duration::from_secs(10),
            )
            .map(|_| "Terminal".to_string())
            .map_err(|e| format!("Terminal: {e}"))
        }
    }
}

/// The Plyterm recipe (module docs). Returns the session name.
fn open_plyterm(
    ply: &Path,
    app: Option<&Path>,
    title: &str,
    argv: &[String],
) -> Result<String, String> {
    let session = session_name(title);
    let listed = || -> Result<bool, String> {
        command::run(ply, &["ls"], QUICK)
            .map(|out| parse_ply_ls(&out).contains(&session))
            .map_err(|e| format!("ply ls: {e}"))
    };
    if listed()? {
        // A window from an earlier open may still show it.
        let _ = command::run(
            Path::new("/usr/bin/pkill"),
            &["-f", &window_pattern(&session)],
            QUICK,
        );
        command::run(ply, &["delete", &session], QUICK)
            .map_err(|e| format!("ply delete {session}: {e}"))?;
    }
    match app {
        Some(app) => command::run(
            Path::new("/usr/bin/open"),
            &["-na", &app.to_string_lossy(), "--args", "attach", &session],
            QUICK,
        )
        .map(|_| ())
        .map_err(|e| format!("open Plyterm: {e}"))?,
        None => spawn_detached(ply, &["attach", &session])
            .map_err(|e| format!("ply attach {session}: {e}"))?,
    }
    let deadline = Instant::now() + PLYTERM_READY;
    while !listed()? {
        if Instant::now() >= deadline {
            return Err(format!("Plyterm did not open session {session}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let send = |text: &str| {
        command::run(ply, &["send", &session, text], QUICK)
            .map(|_| ())
            .map_err(|e| format!("ply send {session}: {e}"))
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let script = std::env::temp_dir().join(format!(
        "pk-{:x}",
        (nanos as u64) ^ (u64::from(std::process::id()) << 40)
    ));
    let go = script.with_extension("go");
    let _ = std::fs::remove_file(&go);
    std::fs::write(&script, plyterm_script(ply, &session, &script, &go, argv))
        .map_err(|e| format!("write {}: {e}", script.display()))?;
    let line = typed_line(&script);
    let begun = Instant::now();
    let mut typed = 0;
    // The script deletes itself when it starts.
    while script.exists() {
        let elapsed = begun.elapsed();
        if elapsed >= SHELL_READY {
            let _ = std::fs::remove_file(&script);
            let _ = command::run(
                Path::new("/usr/bin/pkill"),
                &["-f", &window_pattern(&session)],
                QUICK,
            );
            let _ = command::run(ply, &["delete", &session], QUICK);
            return Err(format!(
                "the shell in Plyterm session {session} did not start within {} s",
                SHELL_READY.as_secs()
            ));
        }
        if RETYPE_AT_MS
            .get(typed)
            .is_some_and(|&ms| elapsed >= Duration::from_millis(ms))
        {
            if let Err(e) = send(&line) {
                let _ = std::fs::remove_file(&script);
                return Err(e);
            }
            typed += 1;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // Every `ply send` has returned, so nothing more reaches the terminal:
    // the script may flush it and run the command.
    std::fs::write(&go, b"").map_err(|e| format!("write {}: {e}", go.display()))?;
    say!(
        "terminal: {session} started after {} ms ({typed} typed)",
        begun.elapsed().as_millis()
    );
    Ok(session)
}

/// Start `bin args…` in its own process group with stdio closed, not
/// waited for (`ply attach` runs its window until it is closed).
fn spawn_detached(bin: &Path, args: &[&str]) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(bin);
    cmd.args(args)
        .env("PLY_FOREGROUND", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    // Reap it whenever it exits, so it never lingers as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_hold_tail_reports_the_exit_status_and_waits_for_enter() {
        use std::io::Write;
        let argv = held(&s(&["/bin/sh", "-c", "echo out; exit 3"]));
        assert_eq!(argv[..2], s(&["/bin/sh", "-c"]));
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Without the Enter it would wait; give it one.
        child.stdin.take().unwrap().write_all(b"\n").unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(text, "out\n\n[exit 3] press Enter to close");
        assert!(out.status.success(), "the tail itself exits 0");
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(shell_quote("searxng"), "searxng");
        assert_eq!(
            shell_quote("/opt/homebrew/bin/podman"),
            "/opt/homebrew/bin/podman"
        );
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(
            shell_line(&s(&["sh", "-c", "command -v bash >/dev/null && exec bash"])),
            "sh -c 'command -v bash >/dev/null && exec bash'"
        );
    }

    /// What a real shell makes of `shell_line`: the same words back.
    #[cfg(unix)]
    #[test]
    fn a_shell_reads_the_words_back() {
        let argv = s(&[
            "podman",
            "exec",
            "-it",
            "my box",
            "sh",
            "-c",
            "command -v bash >/dev/null && exec bash || exec sh",
            "it's \"$HOME\" `x` \\ ;",
            "",
        ]);
        let script = format!("printf '%s\\n' {}", shell_line(&argv));
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        let got: Vec<String> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(got, argv);
    }

    #[test]
    fn auto_takes_the_first_installed_in_order() {
        let p = |x: &str| Some(PathBuf::from(x));
        let all = Installed {
            ply: p("/u/.local/bin/ply"),
            plyterm_app: None,
            ghostty: p("/Applications/Ghostty.app"),
            kitty: p("/Applications/kitty.app"),
            terminal: p("/System/Applications/Utilities/Terminal.app"),
        };
        assert_eq!(choose("auto", &all), Ok(Kind::Plyterm));
        let no_ply = Installed {
            ply: None,
            ..all.clone()
        };
        assert_eq!(choose("auto", &no_ply), Ok(Kind::Ghostty));
        let only_terminal = Installed {
            terminal: p("/T.app"),
            ..Installed::default()
        };
        assert_eq!(choose("auto", &only_terminal), Ok(Kind::Terminal));
        assert_eq!(choose("nonsense", &only_terminal), Ok(Kind::Terminal));
        assert_eq!(choose("kitty", &all), Ok(Kind::Kitty), "an explicit choice");
        assert_eq!(
            choose("ghostty", &only_terminal),
            Err("Ghostty is not installed".into())
        );
        assert!(choose("auto", &Installed::default()).is_err());
    }

    #[test]
    fn plyterm_session_names() {
        assert_eq!(session_name("searxng"), "pluck-searxng");
        assert_eq!(session_name("searxng logs"), "pluck-searxng-logs");
        assert_eq!(
            session_name("podman-machine-default"),
            "pluck-podman-machine-default"
        );
        assert_eq!(session_name("My_Box  (2)!"), "pluck-my-box-2");
        assert_eq!(session_name("***"), "pluck-run");
        assert_eq!(session_name(&"x".repeat(80)).len(), "pluck-".len() + 40);
        assert_eq!(
            parse_ply_ls("* claude-dev\n  editor\n* pluck-searxng\n"),
            ["claude-dev", "editor", "pluck-searxng"]
        );
    }

    #[test]
    fn the_typed_line_and_the_script() {
        let script = Path::new("/var/folders/x y/T/pk-1f");
        assert_eq!(typed_line(script), " /bin/sh '/var/folders/x y/T/pk-1f'");
        let text = plyterm_script(
            Path::new("/Users/me/.local/bin/ply"),
            "pluck-searxng",
            Path::new("/tmp/pk-1f"),
            Path::new("/tmp/pk-1f.go"),
            &s(&["podman", "exec", "-it", "searxng", "sh"]),
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "rm -f /tmp/pk-1f", "deletes itself first");
        assert!(lines[1].contains("[ ! -e /tmp/pk-1f.go ]"), "waits for go");
        assert!(lines[3].contains("tcflush"), "flushes the typed copies");
        assert_eq!(
            &lines[4..],
            [
                "clear",
                "trap : INT",
                "podman exec -it searxng sh",
                "/usr/bin/pkill -f 'ply attach pluck-searxng$'",
                "/Users/me/.local/bin/ply delete pluck-searxng >/dev/null 2>&1",
            ]
        );
        // Ten copies of a line this long stay under the 1 KiB input queue.
        let long = std::env::temp_dir().join("pk-ffffffffffffffff");
        assert!(RETYPE_AT_MS.len() * (typed_line(&long).len() + 1) < 1000);
    }

    /// The script, run for real with a fake `ply`: it deletes itself,
    /// waits for `go`, and its tail still runs when Ctrl+c ends the
    /// command (`sh` with the no-op trap carries on where the command
    /// died of SIGINT).
    #[cfg(unix)]
    #[test]
    fn the_script_runs_its_tail_after_an_interrupt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pluck-test-ply-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        let ply = dir.join("ply");
        std::fs::write(
            &ply,
            format!(
                "#!/bin/sh\necho \"$@\" >> {}\n",
                shell_quote(&log.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ply, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = dir.join("pk-test");
        let go = script.with_extension("go");
        // Both get SIGINT, as Ctrl+c sends it to the foreground group;
        // the command dies of it, as `podman logs -f` does.
        let argv = s(&["/bin/sh", "-c", "kill -INT $PPID $$; sleep 5"]);
        std::fs::write(
            &script,
            plyterm_script(&ply, "pluck-test-zz9", &script, &go, &argv),
        )
        .unwrap();
        let mut child = std::process::Command::new("/bin/sh")
            .arg(&script)
            .env("TERM", "dumb")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let t = Instant::now();
        while script.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!script.exists(), "the script deleted itself");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!log.exists(), "nothing runs before go");
        std::fs::write(&go, b"").unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "delete pluck-test-zz9\n",
            "the tail ran"
        );
        assert!(!go.exists(), "go is removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live (macOS with Plyterm, opens a window): the command gets none of
    /// the extra typed copies as input, and the window and session go when
    /// it ends. `cargo test --release plyterm_live -- --ignored`.
    #[test]
    #[ignore]
    fn plyterm_live_the_command_reads_only_what_is_typed_to_it() {
        let inst = Installed::detect();
        let ply = inst.ply.clone().expect("ply installed");
        let dir = std::env::temp_dir().join(format!("pluck-test-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("stdin");
        let argv = s(&[
            "/bin/sh",
            "-c",
            &format!("cat > {}", shell_quote(&out.to_string_lossy())),
        ]);
        let t = Instant::now();
        let opened = open(Kind::Plyterm, &inst, "live test", &argv, false).unwrap();
        eprintln!("{opened}: started in {} ms", t.elapsed().as_millis());
        let session = session_name("live test");
        std::thread::sleep(Duration::from_millis(500));
        command::run(&ply, &["send", &session, "only this"], QUICK).unwrap();
        command::run(&ply, &["send", "-n", &session, "\u{4}"], QUICK).unwrap();
        let t = Instant::now();
        while parse_ply_ls(&command::run(&ply, &["ls"], QUICK).unwrap()).contains(&session) {
            assert!(t.elapsed() < Duration::from_secs(5), "session deleted");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "only this\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn applescript_strings_escape_quotes_and_backslashes() {
        assert_eq!(applescript_string(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(Kind::from_config("terminal"), Some(Kind::Terminal));
        assert_eq!(Kind::from_config("auto"), None);
    }
}
