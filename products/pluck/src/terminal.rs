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
//! Leftovers (3.8.0): a `pluck-*` session whose window was closed while
//! its command still ran stays on Ply's daemon. `reap` deletes the ones
//! `ply ls` shows without a window (only `pluck-` names, which only
//! `session_name` makes); it runs at daemon start, before each Plyterm
//! open and when the Containers source opens. Ply 2.7.0's plain `ls`
//! marks every live session `*`, window or not (measured 2026-11-05), so
//! `reap` reads `ls --json`'s `windows_open` when it answers (3.16.0).
//! Ply 2.8.0's plain `ls` adds `  (N windows)` after a session a window
//! shows; the plain fallback reads that suffix, and strips it from the
//! name (3.16.1). (3.7.0's `hold`, a window waiting for Enter, went with
//! Kludge's terminals: Kludge runs in the panel now.)
//!
//! `type_into` (3.8.0, Kludge's Open Kludge) types a line into one of the
//! user's own sessions with `ply send` and brings Plyterm forward; it
//! never creates a session.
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
    /// Linux (3.38.0): Ply only, through its `ply` CLI (a session's
    /// window is `ply attach`, detached); there are no app bundles.
    pub fn detect() -> Installed {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return Installed::default();
        }
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let app = |name: &str| -> Option<PathBuf> {
            if !cfg!(target_os = "macos") {
                return None;
            }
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
            .find(|p| cfg!(target_os = "macos") && p.is_dir()),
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

/// The session names `ply ls` prints (`* name`, `* name  (2 windows)`).
pub fn parse_ply_ls(out: &str) -> Vec<String> {
    parse_ply_sessions(out)
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

/// `name  (1 window)` / `name  (3 windows)` (Ply 2.8.0): the name and the
/// count; None without that suffix.
fn windows_suffix(l: &str) -> Option<(&str, u32)> {
    let (name, rest) = l.rsplit_once(" (")?;
    let rest = rest.strip_suffix(')')?;
    let n = rest
        .strip_suffix(" windows")
        .or_else(|| rest.strip_suffix(" window"))?;
    Some((name.trim_end(), n.parse().ok()?))
}

/// `ply ls`: each session and whether a window shows it. Before 2.7.0 a
/// `*` said so; from 2.7.0 `*` marks every live session, and 2.8.0 says
/// `(N windows)` after a session a window shows. So once any line has
/// that suffix, it alone says so; without one anywhere, `*` does (an
/// older Ply; on 2.7.0 or 2.8.0 that counts every live session as shown,
/// which `reap` reads as "keep": it deletes only what it is sure of).
pub fn parse_ply_sessions(out: &str) -> Vec<(String, bool)> {
    let lines: Vec<(bool, &str)> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.strip_prefix('*') {
            Some(rest) => (true, rest.trim()),
            None => (false, l),
        })
        .collect();
    let worded = lines.iter().any(|(_, l)| windows_suffix(l).is_some());
    lines
        .into_iter()
        .map(|(star, l)| match windows_suffix(l) {
            Some((name, n)) => (name.to_string(), n > 0),
            None => (l.to_string(), star && !worded),
        })
        .filter(|(n, _)| !n.is_empty())
        .collect()
}

/// A session `open` made (`session_name`): the only ones `reap` touches.
pub fn is_pluck_session(name: &str) -> bool {
    name.starts_with("pluck-")
}

/// Delete the `pluck-*` sessions `ply ls` lists without a window: their
/// window was closed while the command ran (or waited). Never any other
/// session. Returns the names deleted.
pub fn reap(ply: &Path) -> Vec<String> {
    // Ply 2.7.0: whether a window shows each session, from `ls --json`.
    let listed = match command::run(ply, &["ls", "--json"], QUICK)
        .ok()
        .and_then(|o| crate::ply::sessions(&o).ok())
    {
        Some(all) => all
            .into_iter()
            .map(|s| (s.name, s.windows_open > 0))
            .collect(),
        None => match command::run(ply, &["ls"], QUICK) {
            Ok(out) => parse_ply_sessions(&out),
            Err(_) => return Vec::new(),
        },
    };
    let mut gone = Vec::new();
    for (name, attached) in listed {
        if attached || !is_pluck_session(&name) {
            continue;
        }
        match command::run(ply, &["delete", &name], QUICK) {
            Ok(_) => {
                say!("terminal: deleted leftover Ply session {name}");
                gone.push(name);
            }
            Err(e) => say!("terminal: ply delete {name}: {e}"),
        }
    }
    gone
}

/// `reap` on a thread, when `ply` is installed. Never from a scratch,
/// isolated daemon (`PLUCK_ISOLATED`, 3.17.4): its `ply` would list (and
/// delete leftover `pluck-*` sessions of) whatever Ply its environment
/// reaches, the user's own, or start a daemon of its own and leave it.
/// The lookup (10 to 30 file checks) is on the thread too (3.31.3: it ran
/// on the drawing thread each time Containers opened).
pub fn reap_in_background() {
    if crate::store::isolated() {
        say!("terminal: isolated: no reap of Ply sessions");
        return;
    }
    std::thread::spawn(|| {
        if let Some(ply) = Installed::detect().ply {
            reap(&ply);
        }
    });
}

/// Type `argv` (as a shell line) into Ply session `session`'s focused
/// pane, then bring Plyterm forward: activated when a window shows the
/// session, else a window attached to it (`attach` on a session that
/// exists only attaches). Never creates a session: one `ply ls` no longer
/// lists is an error. Blocking; run it on a thread.
pub fn type_into(
    inst: &Installed,
    session: &str,
    attached: bool,
    argv: &[String],
) -> Result<(), String> {
    let ply = inst.ply.as_deref().ok_or("Plyterm is not installed")?;
    let listed = command::run(ply, &["ls"], QUICK)
        .map(|out| parse_ply_ls(&out).iter().any(|s| s == session))
        .map_err(|e| format!("ply ls: {e}"))?;
    if !listed {
        return Err(format!("Ply session {session} is gone"));
    }
    command::run(ply, &["send", session, &shell_line(argv)], QUICK)
        .map_err(|e| format!("ply send {session}: {e}"))?;
    let app = inst
        .plyterm_app
        .as_ref()
        .map(|a| a.to_string_lossy().into_owned());
    let r = match (&app, attached) {
        (Some(app), true) => command::run(Path::new("/usr/bin/open"), &["-a", app], QUICK),
        (Some(app), false) => command::run(
            Path::new("/usr/bin/open"),
            &["-na", app, "--args", "attach", session],
            QUICK,
        ),
        (None, true) => Ok(String::new()),
        (None, false) => spawn_detached(ply, &["attach", session])
            .map(|_| String::new())
            .map_err(|e| command::Failure::Spawn(e.to_string())),
    };
    r.map(|_| ()).map_err(|e| format!("open Plyterm: {e}"))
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
    // Sessions whose window was closed earlier go first.
    reap(ply);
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
    write_private(
        &script,
        plyterm_script(ply, &session, &script, &go, argv).as_bytes(),
    )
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
    write_private(&go, b"").map_err(|e| format!("write {}: {e}", go.display()))?;
    say!(
        "terminal: {session} started after {} ms ({typed} typed)",
        begun.elapsed().as_millis()
    );
    Ok(session)
}

/// Start `bin args…` in its own process group with stdio closed, not
/// waited for (`ply attach` runs its window until it is closed).
fn spawn_detached(bin: &Path, args: &[&str]) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(crate::command::guarded(bin, args).as_ref());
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

/// A new owner-only (0600) file: refused if the name exists (no
/// following a planted link in the temp dir).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(bytes)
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
        assert_eq!(
            parse_ply_sessions("* claude-dev\n  editor\n\n"),
            [
                ("claude-dev".to_string(), true),
                ("editor".to_string(), false)
            ]
        );
        // Ply 2.8.0: `*` is every live session; `(N windows)` says a
        // window shows it, and is not part of the name.
        let plain_28 = "* claude-dev  (1 window)\n* pluck-logs\n  old\n* pluck-ui  (3 windows)\n";
        assert_eq!(
            parse_ply_sessions(plain_28),
            [
                ("claude-dev".to_string(), true),
                ("pluck-logs".to_string(), false),
                ("old".to_string(), false),
                ("pluck-ui".to_string(), true)
            ]
        );
        assert_eq!(
            parse_ply_ls(plain_28),
            ["claude-dev", "pluck-logs", "old", "pluck-ui"]
        );
        // Live but no window anywhere (2.7.0 or 2.8.0): kept, never guessed.
        assert_eq!(
            parse_ply_sessions("* pluck-logs\n"),
            [("pluck-logs".to_string(), true)]
        );
        assert_eq!(windows_suffix("a (b)"), None);
        assert_eq!(windows_suffix("x  (0 windows)"), Some(("x", 0)));
        assert!(is_pluck_session(&session_name("searxng logs")));
        assert!(!is_pluck_session("claude-dev"));
        assert!(!is_pluck_session("my-pluck-notes"));
    }

    /// A fake `ply` that lists a few sessions and records the rest.
    #[cfg(unix)]
    fn fake_ply(dir: &Path, ls: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let log = dir.join("log");
        let ply = dir.join("ply");
        std::fs::write(
            &ply,
            format!(
                "#!/bin/sh\nif [ \"$1\" = ls ]; then printf '{ls}'; exit 0; fi\necho \"$@\" >> {}\n",
                shell_quote(&log.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ply, std::fs::Permissions::from_mode(0o755)).unwrap();
        (ply, log)
    }

    #[cfg(unix)]
    #[test]
    fn reap_deletes_only_pluck_sessions_without_a_window() {
        let dir = std::env::temp_dir().join(format!("pluck-test-reap-{}", std::process::id()));
        let (ply, log) = fake_ply(
            &dir,
            "* claude-dev\\n  editor\\n* pluck-searxng\\n  pluck-kludge-http-send\\n  pluck-searxng-logs\\n",
        );
        assert_eq!(reap(&ply), ["pluck-kludge-http-send", "pluck-searxng-logs"]);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "delete pluck-kludge-http-send\ndelete pluck-searxng-logs\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ply 2.7.0: `ls --json`'s `windows_open`, not plain `ls`'s `*`
    /// (which marks every live session).
    #[cfg(unix)]
    #[test]
    fn reap_reads_ply_2_7s_windows_open() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pluck-test-reap27-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        let json = dir.join("ls.json");
        std::fs::write(
            &json,
            r#"[{"name":"pluck-searxng","live":true,"windows_open":1,"last_used":0,"tabs":[]},
                {"name":"pluck-logs","live":true,"windows_open":0,"last_used":0,"tabs":[]},
                {"name":"claude-dev","live":true,"windows_open":0,"last_used":0,"tabs":[]}]"#,
        )
        .unwrap();
        let ply = dir.join("ply");
        std::fs::write(
            &ply,
            format!(
                "#!/bin/sh\nif [ \"$1 $2\" = 'ls --json' ]; then cat {}; exit 0; fi\n\
                 if [ \"$1\" = ls ]; then printf '* pluck-searxng\\n* pluck-logs\\n* claude-dev\\n'; exit 0; fi\n\
                 echo \"$@\" >> {}\n",
                shell_quote(&json.to_string_lossy()),
                shell_quote(&log.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ply, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(reap(&ply), ["pluck-logs"]);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "delete pluck-logs\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ply 2.8.0's plain `ls`, when `--json` does not answer: the
    /// `(N windows)` suffix, not `*`, says a window shows a session.
    #[cfg(unix)]
    #[test]
    fn reap_falls_back_to_ply_2_8s_plain_window_counts() {
        let dir = std::env::temp_dir().join(format!("pluck-test-reap28-{}", std::process::id()));
        // The fake prints this for `ls --json` too: not JSON, so the
        // fallback is what reads it.
        let (ply, log) = fake_ply(
            &dir,
            "* claude-dev  (1 window)\\n* pluck-searxng  (2 windows)\\n* pluck-logs\\n  pluck-old\\n",
        );
        assert_eq!(reap(&ply), ["pluck-logs", "pluck-old"]);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "delete pluck-logs\ndelete pluck-old\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn type_into_sends_the_quoted_line_and_never_creates_a_session() {
        let dir = std::env::temp_dir().join(format!("pluck-test-type-{}", std::process::id()));
        let (ply, log) = fake_ply(&dir, "* scratch\\n");
        let inst = Installed {
            ply: Some(ply),
            ..Installed::default()
        };
        let argv = s(&["/u/bin/kludge", "/src/my repo/main.py:20"]);
        type_into(&inst, "scratch", true, &argv).unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "send scratch /u/bin/kludge '/src/my repo/main.py:20'\n"
        );
        let e = type_into(&inst, "gone-one", true, &argv).unwrap_err();
        assert_eq!(e, "Ply session gone-one is gone");
        assert_eq!(
            std::fs::read_to_string(&log).unwrap().lines().count(),
            1,
            "nothing sent to a session that is not there"
        );
        let _ = std::fs::remove_dir_all(&dir);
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
        if std::env::var_os("PLUCK_LIVE_REAL_TOOLS").is_none() {
            eprintln!(
                "skipped: drives the user's real tools; set PLUCK_LIVE_REAL_TOOLS=1 to run it"
            );
            return;
        }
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
        let opened = open(Kind::Plyterm, &inst, "live test", &argv).unwrap();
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

    /// Live (macOS with Plyterm, opens two windows): `type_into` types
    /// into a throwaway session; `reap` keeps every session that is not
    /// Pluck's or still has a window. Touches no session it did not
    /// create. (Plyterm's windows live in one `ply` process, so a test
    /// cannot close one; a closed window's session is the fake-`ply`
    /// test's.) `cargo test plyterm_live_reap -- --ignored`.
    #[test]
    #[ignore]
    fn plyterm_live_reap_and_type_into_throwaway_sessions() {
        if std::env::var_os("PLUCK_LIVE_REAL_TOOLS").is_none() {
            eprintln!(
                "skipped: drives the user's real tools; set PLUCK_LIVE_REAL_TOOLS=1 to run it"
            );
            return;
        }
        let inst = Installed::detect();
        let ply = inst.ply.clone().expect("ply installed");
        let app = inst.plyterm_app.clone().expect("Plyterm.app");
        let ls = || parse_ply_sessions(&command::run(&ply, &["ls"], QUICK).unwrap());
        let before = ls();
        let wait = |what: &str, ok: &dyn Fn() -> bool, secs: u64| {
            let t = Instant::now();
            while !ok() {
                assert!(t.elapsed() < Duration::from_secs(secs), "{what}");
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let open_window = |name: &str| {
            command::run(
                Path::new("/usr/bin/open"),
                &["-na", &app.to_string_lossy(), "--args", "attach", name],
                QUICK,
            )
            .unwrap();
        };
        let state = |name: &str| ls().into_iter().find(|(n, _)| n == name).map(|(_, a)| a);
        let pid = std::process::id();
        let mine = format!("zz-live-{pid}");
        let ours = format!("pluck-zz-live-{pid}");
        assert!(state(&mine).is_none() && state(&ours).is_none());
        open_window(&mine);
        open_window(&ours);
        wait(
            "the sessions open",
            &|| state(&mine) == Some(true) && state(&ours) == Some(true),
            5,
        );
        std::thread::sleep(Duration::from_secs(8)); // the shell starts
        let marker = std::env::temp_dir().join(format!("pluck-typed-{pid}"));
        let _ = std::fs::remove_file(&marker);
        let argv = vec!["touch".to_string(), marker.to_string_lossy().into_owned()];
        type_into(&inst, &mine, true, &argv).unwrap();
        wait("the typed line ran", &|| marker.exists(), 10);
        let _ = std::fs::remove_file(&marker);
        let gone = reap(&ply);
        let kept = |n: &String| !gone.contains(n);
        assert!(kept(&mine) && kept(&ours), "{gone:?}");
        for (n, attached) in &before {
            assert!(
                kept(n) || (!attached && is_pluck_session(n)),
                "{n} was not Pluck's leftover"
            );
        }
        command::run(&ply, &["delete", &mine], QUICK).unwrap();
        command::run(&ply, &["delete", &ours], QUICK).unwrap();
        assert!(state(&mine).is_none() && state(&ours).is_none());
        eprintln!("before {before:?}, reaped {gone:?}, after {:?}", ls());
    }

    #[test]
    fn applescript_strings_escape_quotes_and_backslashes() {
        assert_eq!(applescript_string(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(Kind::from_config("terminal"), Some(Kind::Terminal));
        assert_eq!(Kind::from_config("auto"), None);
    }
}
