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
//!   100 ms, up to 3 s) the command is typed in with `ply send`, followed
//!   by a tail that closes the window and deletes the session when the
//!   command ends: a dead last pane does not close a Plyterm window, so
//!   `exec <command>` alone would leave an empty window behind.
//! - Ghostty: `open -na Ghostty.app --args -e <argv…>`.
//! - kitty: `open -na kitty.app --args <argv…>`.
//! - Terminal.app: `osascript`, `do script "<quoted argv>"`, `activate`.
//!
//! Arguments are POSIX shell-quoted wherever a shell sees them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// The line typed into the Plyterm session: clear the echo, run the
/// command, then close the window and delete the session.
fn plyterm_line(ply: &Path, session: &str, argv: &[String]) -> String {
    format!(
        " clear; {}; /usr/bin/pkill -f {}; {} delete {} >/dev/null 2>&1",
        shell_line(argv),
        shell_quote(&window_pattern(session)),
        shell_quote(&ply.to_string_lossy()),
        session
    )
}

const QUICK: Duration = Duration::from_secs(3);
/// How long Plyterm gets to list the new session.
const PLYTERM_READY: Duration = Duration::from_secs(3);

/// Open `argv` in the `kind` terminal (from `resolve`), titled after
/// `title`. Blocking (Plyterm takes a few hundred ms); run it on a
/// thread. Returns where it opened, for the log.
pub fn open(kind: Kind, inst: &Installed, title: &str, argv: &[String]) -> Result<String, String> {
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
    let line = plyterm_line(ply, &session, argv);
    command::run(ply, &["send", &session, &line], QUICK)
        .map_err(|e| format!("ply send {session}: {e}"))?;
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
    fn the_plyterm_line_runs_then_closes_its_window() {
        let line = plyterm_line(
            Path::new("/Users/me/.local/bin/ply"),
            "pluck-searxng",
            &s(&["podman", "exec", "-it", "searxng", "sh"]),
        );
        assert_eq!(
            line,
            " clear; podman exec -it searxng sh; /usr/bin/pkill -f 'ply attach pluck-searxng$'; \
             /Users/me/.local/bin/ply delete pluck-searxng >/dev/null 2>&1"
        );
    }

    #[test]
    fn applescript_strings_escape_quotes_and_backslashes() {
        assert_eq!(applescript_string(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(Kind::from_config("terminal"), Some(Kind::Terminal));
        assert_eq!(Kind::from_config("auto"), None);
    }
}
