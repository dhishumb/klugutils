//! Which program `editor.command` runs (`config-edit`, `edit-text`, `edit-url`).
//!
//! qutebrowser's default, `gvim -f {file} ...`, is missing on most machines. While the
//! setting is still at that default, Ermine looks for an editor instead: `$VISUAL`, then
//! `$EDITOR`; a GUI editor gets its wait flag, a terminal editor runs in a terminal found on
//! the system; then gvim itself; then the platform's "open with the text editor" launcher.
//! A command the user set is run as given. Pure: the shell supplies the environment and the
//! `which` lookup, and on Linux what it learnt from other programs (the Ply session from
//! `ply ls --json`, whether `xdg-open` would open a window), so every branch is unit-tested
//! here.

use crate::split::split;

/// What resolution reads from the environment.
#[derive(Debug, Clone, Default)]
pub struct EditorEnv {
    pub visual: Option<String>,
    pub editor: Option<String>,
    /// The terminal Ermine was started from, if any: `$TERM_PROGRAM`, or `ply` when `$PLY`
    /// is set (Ply's panes say `TERM_PROGRAM=ghostty` for the image tools).
    pub term_program: Option<String>,
    pub macos: bool,
    /// Linux: the live Ply session a terminal editor opens in, as a new tab ([`ply_session`]
    /// of `ply ls --json`). None when Ply is not installed or no plyd runs: Ermine never
    /// starts one.
    pub ply_session: Option<String>,
    /// Linux: why `xdg-open` would open no window for the file (its default application runs
    /// in a terminal, or there is none), when the shell found out; None when it would, or
    /// when nothing could be learnt (then `xdg-open` is tried).
    pub xdg_open_unusable: Option<String>,
}

/// Placeholder for the file a terminal that returns at once ([`Terminal::returns_at_once`])
/// gets the editor's exit status in: `process::edit_file` fills it with a new path and waits
/// for that file instead of the launcher.
pub const DONE: &str = "{done}";

/// The shell line that runs the editor (`"$@"`) and writes its exit status to `$0` (the
/// [`DONE`] file); 129 when the terminal hangs up first (its tab was closed).
///
/// The editor runs in the background with the shell's stdin (the terminal) and the shell
/// `wait`s: a shell runs a trap only once its foreground command ends, and Ply closes a
/// pane by sending SIGHUP to the pane's process alone (the editor, in the same process
/// group, gets none) and SIGKILL a moment later, so with the editor in the foreground the
/// trap never ran and no status was written (seen 2026-12-19 with Ply 3.29.2 in a Debian
/// container). `wait` is cut short by the signal: the trap passes SIGHUP on to the editor,
/// writes 129 and exits.
pub const DONE_SCRIPT: &str = r#"trap 'kill -HUP "$p" 2>/dev/null; echo 129 >"$0"; exit 129' HUP TERM; exec 3<&0; "$@" <&3 3<&- & p=$!; wait "$p"; s=$?; echo "$s" >"$0"; exit "$s""#;

/// `editor.command`'s default, qutebrowser's.
pub fn is_default(command: &[String]) -> bool {
    crate::settings::default_value("editor.command")
        .is_some_and(|d| d == crate::config::Value::List(strs(command)))
}

fn strs(command: &[String]) -> Vec<crate::config::Value> {
    command
        .iter()
        .map(|s| crate::config::Value::Str(s.clone()))
        .collect()
}

/// GUI editors that return at once unless told to wait, and the flag that makes them wait.
const GUI_EDITORS: &[(&str, &str)] = &[
    ("code", "--wait"),
    ("code-insiders", "--wait"),
    ("cursor", "--wait"),
    ("zed", "--wait"),
    ("subl", "-w"),
    ("mate", "-w"),
    ("gvim", "-f"),
    ("mvim", "-f"),
];

/// A terminal that can run a command in a new window, and the argv that does it.
struct Terminal {
    /// What names this terminal in [`EditorEnv::term_program`] (and in messages).
    term_program: &'static str,
    /// What `which` must find: a program name, or an app bundle path on macOS.
    probe: &'static str,
    macos: bool,
    /// Argv before the editor's own argv; `{probe}` is the found path, `{session}` the
    /// [`EditorEnv::ply_session`] (none: this terminal is skipped).
    prefix: &'static [&'static str],
    /// The editor's argv goes into the prefix's last argument as one shell command line
    /// (each word quoted, the file as `'{file}'`, see [`fill`]) instead of after it.
    joined: bool,
    /// The launcher returns once the editor is started (`ply run`), not when it exits: the
    /// editor runs under `/bin/sh -c` [`DONE_SCRIPT`], which writes its exit status to the
    /// [`DONE`] file the watcher waits for.
    returns_at_once: bool,
}

/// Only terminals whose argv was verified on a real machine are listed.
///
/// macOS (2026-10-28, macOS 27, Ghostty 1.4.0): `open -W` returns when the editor exits,
/// because the instance quits with its last window.
///
/// Linux (2026-12-19, in a Debian 12 container on Xvfb with openbox; each ran a script
/// "editor" on a file and the script's mark was checked): Ply first, the suite's own
/// terminal, when a plyd runs with a live session (Ply 3.29.2 built from this tree: `ply
/// run SESSION --tab -- ...` opened a tab in it and returned at once; the editor had the
/// pane's terminal, the done file said 0 after a clean exit and 129 after `ply
/// close-pane`); then st (`-e`;
/// suckless, built from source), xterm (`-e`), alacritty (`-e`) and kitty (the argv after
/// its options), which all stay until the editor exits. foot (Wayland only), WezTerm and
/// Ghostty on Linux could not be run there (not packaged by Debian 12) and are not
/// listed.
///
/// Ghostty gets the editor as `--initial-command`, not as `-e EDITOR FILE`: AppKit takes
/// every positional argument that names an existing file as a document to open, and
/// Ghostty (since 1.2.0, GHSA-q9fg-cpmh-c78x) answers a document that is a file with
/// "Allow Ghostty to execute FILE?" and, on Allow, a tab that runs it through the shell
/// (`AppDelegate.application(_:openFile:)`): for the config file, "permission denied".
/// 1.4.0 skips the paths after `-e` (`CommandLineOpenFileFilter`, ghostty 90154e289) by
/// comparing paths, which needs AppKit to report the spelling Ermine passed; with no
/// positional argument there is nothing to open. `-e` also set `shell-integration` (here
/// none: an editor needs none) and quit-after-last-window-closed (kept). The window
/// starts in the file's directory (`{dir}`) rather than the home directory, so an editor
/// plugin that indexes its working directory does not walk into the folders macOS guards
/// (Documents, Desktop, Downloads, other apps' data) and make Ghostty ask for access.
/// Without a `direct:`/`shell:` prefix, every Ghostty with `initial-command` runs the
/// line through a shell.
const TERMINALS: &[Terminal] = &[
    Terminal {
        term_program: "ghostty",
        probe: "/Applications/Ghostty.app",
        macos: true,
        prefix: &[
            "open",
            "-W",
            "-na",
            "{probe}",
            "--args",
            "--quit-after-last-window-closed=true",
            "--shell-integration=none",
            "--working-directory={dir}",
            "--initial-command=",
        ],
        joined: true,
        returns_at_once: false,
    },
    Terminal {
        term_program: "ply",
        probe: "ply",
        macos: false,
        prefix: &[
            "{probe}",
            "run",
            "{session}",
            "--tab",
            "--cwd",
            "{dir}",
            "--title",
            "ermine edit",
            "--",
        ],
        joined: false,
        returns_at_once: true,
    },
    Terminal {
        term_program: "st",
        probe: "st",
        macos: false,
        prefix: &["{probe}", "-e"],
        joined: false,
        returns_at_once: false,
    },
    Terminal {
        term_program: "xterm",
        probe: "xterm",
        macos: false,
        prefix: &["{probe}", "-e"],
        joined: false,
        returns_at_once: false,
    },
    Terminal {
        term_program: "alacritty",
        probe: "alacritty",
        macos: false,
        prefix: &["{probe}", "-e"],
        joined: false,
        returns_at_once: false,
    },
    Terminal {
        term_program: "kitty",
        probe: "kitty",
        macos: false,
        prefix: &["{probe}"],
        joined: false,
        returns_at_once: false,
    },
];

/// The live Ply session to open an editor tab in, from `ply ls --json`: the session of
/// the window focused last (`focused_at`, Ply 3.29.0+), else the live one used last
/// (`last_used`); None when no session is live. A session counts as live when it runs in
/// plyd (`live`); one that is only saved on disk would start shells to open.
pub fn ply_session(ls_json: &serde_json::Value) -> Option<String> {
    let num = |s: &serde_json::Value, key: &str| s.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    let live: Vec<&serde_json::Value> = ls_json
        .as_array()?
        .iter()
        .filter(|s| s.get("live").and_then(|v| v.as_bool()) == Some(true))
        .filter(|s| {
            s.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| !n.is_empty())
        })
        .collect();
    let focused = live
        .iter()
        .filter(|s| num(s, "focused_at") > 0)
        .max_by_key(|s| num(s, "focused_at"));
    let chosen = focused.or_else(|| live.iter().max_by_key(|s| num(s, "last_used")))?;
    chosen.get("name")?.as_str().map(String::from)
}

/// Why a desktop entry (`.desktop` file text) opens no window of its own when `xdg-open`
/// runs it: `Terminal=true` (xdg-open's generic path starts it without a terminal, so it
/// gets none and nothing appears), no `Exec`, or hidden. None when it would.
pub fn desktop_entry_problem(text: &str) -> Option<&'static str> {
    let mut in_entry = false;
    let (mut exec, mut terminal, mut hidden) = (false, false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("Exec", v) => exec = !v.is_empty(),
            ("Terminal", v) => terminal = v == "true",
            ("Hidden", v) => hidden = v == "true",
            _ => {}
        }
    }
    if terminal {
        Some("runs in a terminal")
    } else if hidden {
        Some("is hidden")
    } else if !exec {
        Some("has no Exec line")
    } else {
        None
    }
}

/// `s` as one word of a POSIX shell line: single-quoted, a `'` inside written `'\''`.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A resolved argv with the file filled in: `'{file}'` (a word of a joined command line)
/// becomes the file shell-quoted, then `{file}`, `{dir}` (the directory holding the
/// file) and qutebrowser's `{line}`, `{line0}`, `{column}`, `{column0}` (1-based, then
/// 0-based) are replaced in every argument.
pub fn fill(argv: &[String], file: &str, line: usize, column: usize) -> Vec<String> {
    let dir = match file.rfind('/') {
        Some(0) => "/",
        Some(i) => &file[..i],
        None => ".",
    };
    argv.iter()
        .map(|a| {
            a.replace("'{file}'", &shell_quote(file))
                .replace("{file}", file)
                .replace("{dir}", dir)
                .replace("{line}", &line.to_string())
                .replace("{line0}", &line.saturating_sub(1).to_string())
                .replace("{column}", &column.to_string())
                .replace("{column0}", &column.saturating_sub(1).to_string())
        })
        .collect()
}

fn base_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// The argv to run, `{file}` (and qutebrowser's `{line}`/`{column}` placeholders) still in
/// it, or why there is none. `which` answers with the full path of a program name (or the
/// path itself when it exists, for anything containing `/`).
pub fn resolve(
    configured: &[String],
    env: &EditorEnv,
    which: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<String>, String> {
    let example = if env.macos {
        r#"set editor.command, e.g. ["zed", "--wait", "{file}"]"#
    } else {
        r#"set editor.command, e.g. ["xterm", "-e", "vim", "{file}"]"#
    };
    if !is_default(configured) {
        let Some((program, rest)) = configured.split_first() else {
            return Err(format!("editor.command is empty; {example}"));
        };
        let Some(path) = which(program) else {
            return Err(format!("{program} not found; {example}"));
        };
        return Ok(std::iter::once(path).chain(rest.iter().cloned()).collect());
    }

    let mut why = vec![];
    for (var, value) in [("$VISUAL", &env.visual), ("$EDITOR", &env.editor)] {
        let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        match from_env_var(value, env, which) {
            Ok(argv) => return Ok(argv),
            Err(e) => why.push(format!("{var}={value}: {e}")),
        }
    }
    if env.visual.as_deref().is_none_or(|v| v.trim().is_empty())
        && env.editor.as_deref().is_none_or(|v| v.trim().is_empty())
    {
        why.push("$EDITOR unset".into());
    }
    match which("gvim") {
        Some(path) => {
            return Ok(std::iter::once(path)
                .chain(configured[1..].iter().cloned())
                .collect());
        }
        None => why.insert(0, "gvim missing".into()),
    }
    let fallback: &[&str] = if env.macos {
        &["open", "-W", "-n", "-t", "{file}"]
    } else {
        &["xdg-open", "{file}"]
    };
    // xdg-open "succeeds" with nothing on screen when the file's default application is a
    // terminal one (`vim.desktop`): say so instead of opening nothing.
    match (which(fallback[0]), &env.xdg_open_unusable) {
        (Some(_), Some(unusable)) if !env.macos => why.push(format!("xdg-open: {unusable}")),
        (Some(path), _) => {
            return Ok(std::iter::once(path)
                .chain(fallback[1..].iter().map(|s| s.to_string()))
                .collect());
        }
        (None, _) => why.push(format!("{} missing", fallback[0])),
    }
    Err(format!("no editor found ({}); {example}", why.join(", ")))
}

/// Whether `argv` (from [`resolve`]) is the last resort, `xdg-open {file}`: the shell then
/// asks whether it would open a window ([`EditorEnv::xdg_open_unusable`]) and resolves again.
pub fn is_xdg_open(argv: &[String]) -> bool {
    argv.len() == 2 && base_name(&argv[0]) == "xdg-open" && argv[1] == "{file}"
}

/// `$VISUAL`/`$EDITOR` (shell words, e.g. `code -n`) as an argv.
fn from_env_var(
    value: &str,
    env: &EditorEnv,
    which: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<String>, String> {
    let words = split(value, false);
    let Some((program, args)) = words.split_first() else {
        return Err("empty".into());
    };
    let Some(path) = which(program) else {
        return Err("not found".into());
    };
    let mut argv = vec![path];
    argv.extend(args.iter().cloned());
    if let Some((_, flag)) = GUI_EDITORS.iter().find(|(n, _)| *n == base_name(program)) {
        if !args.iter().any(|a| a == flag) {
            argv.push(flag.to_string());
        }
        argv.push("{file}".into());
        return Ok(argv);
    }
    argv.push("{file}".into());
    let (mut terminal, t) = terminal(env, which)
        .map_err(|tried| format!("a terminal editor, and no terminal was found ({tried})"))?;
    if t.returns_at_once {
        let wrap = ["/bin/sh", "-c", DONE_SCRIPT, DONE].map(String::from);
        return Ok(terminal.into_iter().chain(wrap).chain(argv).collect());
    }
    if !t.joined {
        return Ok(terminal.into_iter().chain(argv).collect());
    }
    let words: Vec<String> = argv
        .iter()
        .map(|w| match w.as_str() {
            "{file}" => "'{file}'".to_string(),
            w => shell_quote(w),
        })
        .collect();
    if let Some(last) = terminal.last_mut() {
        last.push_str(&words.join(" "));
    }
    Ok(terminal)
}

/// The prefix that runs a command in a new terminal window, and the terminal's entry:
/// the terminal Ermine was started from first, then the table's order. Err says what was
/// tried.
fn terminal(
    env: &EditorEnv,
    which: &dyn Fn(&str) -> Option<String>,
) -> Result<(Vec<String>, &'static Terminal), String> {
    let preferred = env.term_program.as_deref().unwrap_or("").to_lowercase();
    let mut candidates: Vec<&'static Terminal> =
        TERMINALS.iter().filter(|t| t.macos == env.macos).collect();
    candidates.sort_by_key(|t| t.term_program != preferred);
    let (mut missing, mut other) = (vec![], vec![]);
    for t in candidates {
        let Some(probe) = which(t.probe) else {
            missing.push(t.term_program);
            continue;
        };
        let mut argv = vec![];
        let mut why = None;
        for part in t.prefix {
            if *part == "{probe}" {
                argv.push(probe.clone());
            } else if *part == "{session}" {
                match &env.ply_session {
                    Some(s) => argv.push(s.clone()),
                    None => why = Some("no live session"),
                }
            } else if argv.is_empty() {
                // The launcher itself (`open`) goes through `which` too.
                match which(part) {
                    Some(p) => argv.push(p),
                    None => why = Some("missing"),
                }
            } else {
                argv.push(part.to_string());
            }
        }
        match why {
            None => return Ok((argv, t)),
            Some(why) => other.push(format!("{}: {why}", t.term_program)),
        }
    }
    if !missing.is_empty() {
        other.push(format!("{}: not installed", missing.join(", ")));
    }
    Err(other.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_cmd() -> Vec<String> {
        match crate::settings::default_value("editor.command") {
            Some(crate::config::Value::List(items)) => items
                .into_iter()
                .map(|v| match v {
                    crate::config::Value::Str(s) => s,
                    other => panic!("{other:?}"),
                })
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    /// A `which` that knows the given programs under `/bin` and the given absolute paths.
    fn which_of(found: &'static [&'static str]) -> impl Fn(&str) -> Option<String> {
        move |name: &str| {
            if name.contains('/') {
                found.contains(&name).then(|| name.to_string())
            } else {
                found.contains(&name).then(|| format!("/bin/{name}"))
            }
        }
    }

    fn mac(visual: Option<&str>, editor: Option<&str>) -> EditorEnv {
        EditorEnv {
            visual: visual.map(String::from),
            editor: editor.map(String::from),
            macos: true,
            ..EditorEnv::default()
        }
    }

    fn linux(editor: Option<&str>) -> EditorEnv {
        EditorEnv {
            editor: editor.map(String::from),
            macos: false,
            ..EditorEnv::default()
        }
    }

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn default_is_qutebrowsers() {
        assert!(is_default(&default_cmd()));
        assert!(!is_default(&v(&["gvim", "-f", "{file}"])));
    }

    #[test]
    fn user_command_is_kept_with_its_path() {
        let got = resolve(
            &v(&["zed", "--wait", "{file}"]),
            &mac(Some("nvim"), None),
            &which_of(&["zed", "nvim"]),
        );
        assert_eq!(got, Ok(v(&["/bin/zed", "--wait", "{file}"])));
    }

    #[test]
    fn user_command_missing_says_so() {
        let got = resolve(&v(&["nosuch", "{file}"]), &mac(None, None), &which_of(&[]));
        assert_eq!(
            got,
            Err(r#"nosuch not found; set editor.command, e.g. ["zed", "--wait", "{file}"]"#.into())
        );
    }

    #[test]
    fn visual_wins_over_editor() {
        let got = resolve(
            &default_cmd(),
            &mac(Some("zed"), Some("code")),
            &which_of(&["zed", "code"]),
        );
        assert_eq!(got, Ok(v(&["/bin/zed", "--wait", "{file}"])));
    }

    #[test]
    fn missing_visual_falls_through_to_editor() {
        let got = resolve(
            &default_cmd(),
            &mac(Some("subl"), Some("code")),
            &which_of(&["code"]),
        );
        assert_eq!(got, Ok(v(&["/bin/code", "--wait", "{file}"])));
    }

    #[test]
    fn gui_wait_flags() {
        for (editor, flag) in [
            ("code", "--wait"),
            ("cursor", "--wait"),
            ("zed", "--wait"),
            ("subl", "-w"),
            ("mate", "-w"),
            ("mvim", "-f"),
            ("gvim", "-f"),
        ] {
            let which = move |name: &str| (name == editor).then(|| format!("/opt/{name}"));
            let got = resolve(&default_cmd(), &mac(None, Some(editor)), &which);
            assert_eq!(
                got,
                Ok(vec![format!("/opt/{editor}"), flag.into(), "{file}".into()]),
                "{editor}"
            );
        }
    }

    #[test]
    fn gui_flag_not_doubled_and_args_kept() {
        let got = resolve(
            &default_cmd(),
            &mac(None, Some("code -n --wait")),
            &which_of(&["code"]),
        );
        assert_eq!(got, Ok(v(&["/bin/code", "-n", "--wait", "{file}"])));
    }

    #[test]
    fn gui_editor_by_full_path() {
        let got = resolve(
            &default_cmd(),
            &mac(None, Some("/usr/local/bin/subl")),
            &which_of(&["/usr/local/bin/subl"]),
        );
        assert_eq!(got, Ok(v(&["/usr/local/bin/subl", "-w", "{file}"])));
    }

    #[test]
    fn terminal_editor_runs_in_ghostty() {
        let got = resolve(
            &default_cmd(),
            &mac(None, Some("nvim")),
            &which_of(&["nvim", "open", "/Applications/Ghostty.app"]),
        );
        assert_eq!(
            got,
            Ok(v(&[
                "/bin/open",
                "-W",
                "-na",
                "/Applications/Ghostty.app",
                "--args",
                "--quit-after-last-window-closed=true",
                "--shell-integration=none",
                "--working-directory={dir}",
                "--initial-command='/bin/nvim' '{file}'",
            ]))
        );
    }

    /// No argument after `--args` is a path: AppKit would hand an existing one to
    /// Ghostty as a document to open, which Ghostty offers to execute ("Allow Ghostty to
    /// execute ...?") and then runs in a tab of its own. The editor and the file are one
    /// shell line in `--initial-command`, quoted however odd the paths are.
    #[test]
    fn ghostty_gets_no_positional_paths() {
        let which = |name: &str| match name {
            "nvim" => Some("/Users/a b/bin/n'vim".to_string()),
            "open" => Some("/usr/bin/open".to_string()),
            "/Applications/Ghostty.app" => Some(name.to_string()),
            _ => None,
        };
        let argv = resolve(&default_cmd(), &mac(None, Some("nvim -p")), &which).unwrap();
        let args = &argv[argv.iter().position(|a| a == "--args").unwrap() + 1..];
        assert!(args.iter().all(|a| a.starts_with("--")), "{args:?}");
        let filled = fill(&argv, "/Users/a b/.ermine/it's.toml", 1, 1);
        let line = filled
            .last()
            .unwrap()
            .strip_prefix("--initial-command=")
            .unwrap();
        assert_eq!(
            split(line, false),
            v(&["/Users/a b/bin/n'vim", "-p", "/Users/a b/.ermine/it's.toml"]),
            "{line}"
        );
        assert!(filled.contains(&"--working-directory=/Users/a b/.ermine".to_string()));
    }

    #[test]
    fn fill_replaces_the_placeholders() {
        let argv = v(&[
            "gvim",
            "-f",
            "{file}",
            "-c",
            "normal {line}G{column0}l",
            "{dir}",
        ]);
        assert_eq!(
            fill(&argv, "/tmp/x/e.txt", 3, 5),
            v(&["gvim", "-f", "/tmp/x/e.txt", "-c", "normal 3G4l", "/tmp/x"])
        );
        assert_eq!(fill(&v(&["{dir}"]), "/e.txt", 1, 1), v(&["/"]));
        assert_eq!(
            fill(&v(&["sh", "-c", "vi '{file}'"]), "/t/a'b", 1, 1),
            v(&["sh", "-c", r"vi '/t/a'\''b'"])
        );
    }

    #[test]
    fn terminal_editor_without_terminal_falls_back() {
        // No Ghostty: $EDITOR=vim cannot run, gvim is missing, TextEdit through `open`.
        let got = resolve(
            &default_cmd(),
            &mac(None, Some("vim")),
            &which_of(&["vim", "open"]),
        );
        assert_eq!(got, Ok(v(&["/bin/open", "-W", "-n", "-t", "{file}"])));
    }

    #[test]
    fn term_program_is_tried_first() {
        let mut env = mac(None, Some("hx"));
        env.term_program = Some("ghostty".into());
        let got = resolve(
            &default_cmd(),
            &env,
            &which_of(&["hx", "open", "/Applications/Ghostty.app"]),
        );
        assert_eq!(
            got.unwrap().last().unwrap(),
            "--initial-command='/bin/hx' '{file}'"
        );
    }

    #[test]
    fn gvim_when_no_env() {
        let cmd = default_cmd();
        let got = resolve(&cmd, &mac(None, None), &which_of(&["gvim", "open"])).unwrap();
        assert_eq!(got[0], "/bin/gvim");
        assert_eq!(got[1..], cmd[1..]);
    }

    #[test]
    fn last_resort_per_platform() {
        let got = resolve(&default_cmd(), &mac(None, None), &which_of(&["open"]));
        assert_eq!(got, Ok(v(&["/bin/open", "-W", "-n", "-t", "{file}"])));
        let linux = EditorEnv {
            macos: false,
            ..mac(None, Some(""))
        };
        let got = resolve(&default_cmd(), &linux, &which_of(&["xdg-open"]));
        assert_eq!(got, Ok(v(&["/bin/xdg-open", "{file}"])));
    }

    #[test]
    fn nothing_found_explains() {
        let got = resolve(&default_cmd(), &linux(None), &which_of(&[]));
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR unset, xdg-open missing); set editor.command, e.g. ["xterm", "-e", "vim", "{file}"]"#.into())
        );
        let got = resolve(&default_cmd(), &linux(Some("nvim")), &which_of(&["nvim"]));
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR=nvim: a terminal editor, and no terminal was found (ply, st, xterm, alacritty, kitty: not installed), xdg-open missing); set editor.command, e.g. ["xterm", "-e", "vim", "{file}"]"#.into())
        );
        let got = resolve(
            &default_cmd(),
            &mac(None, Some("nvim")),
            &which_of(&["nvim"]),
        );
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR=nvim: a terminal editor, and no terminal was found (ghostty: not installed), open missing); set editor.command, e.g. ["zed", "--wait", "{file}"]"#.into())
        );
    }

    /// megabox, 3.15.x: `$EDITOR=kl` (a terminal editor), no gvim, and the default
    /// application for text files is `vim.desktop` (`Terminal=true`), which xdg-open starts
    /// with no terminal: nothing appeared and nothing was said. Now Ply's live session gets
    /// a tab with the editor in it.
    #[test]
    fn terminal_editor_opens_in_a_ply_tab() {
        let mut env = linux(Some("kl"));
        env.ply_session = Some("work".into());
        let got = resolve(&default_cmd(), &env, &which_of(&["kl", "ply", "xdg-open"]));
        assert_eq!(
            got,
            Ok(v(&[
                "/bin/ply",
                "run",
                "work",
                "--tab",
                "--cwd",
                "{dir}",
                "--title",
                "ermine edit",
                "--",
                "/bin/sh",
                "-c",
                DONE_SCRIPT,
                DONE,
                "/bin/kl",
                "{file}",
            ]))
        );
        // The file and its directory go in as words, never into the script.
        let filled = fill(&got.unwrap(), "/h/a b/.ermine/config.toml", 1, 1);
        assert_eq!(filled[5], "/h/a b/.ermine");
        assert_eq!(filled[11], DONE_SCRIPT);
        assert_eq!(filled.last().unwrap(), "/h/a b/.ermine/config.toml");
    }

    /// The done script runs the editor's argv as given, passes its exit status on and
    /// writes it to `$0`.
    #[test]
    fn done_script_reports_the_status() {
        let dir = std::env::temp_dir().join(format!("ermine-done-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let done = dir.join("done");
        for (code, line) in [(0, "exit 0"), (3, "exit 3")] {
            let _ = std::fs::remove_file(&done);
            let status = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    DONE_SCRIPT,
                    &done.to_string_lossy(),
                    "/bin/sh",
                    "-c",
                    line,
                ])
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(code));
            assert_eq!(
                std::fs::read_to_string(&done).unwrap().trim(),
                code.to_string()
            );
        }
        // The editor reads the terminal: the shell's stdin, not /dev/null.
        let _ = std::fs::remove_file(&done);
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", DONE_SCRIPT, &done.to_string_lossy()])
            .args(["/bin/sh", "-c", r#"read x; [ "$x" = typed ] || exit 5"#])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write as _;
        writeln!(child.stdin.take().unwrap(), "typed").unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(0));
        // A hangup to the shell alone (how Ply closes a pane) while the editor runs: 129
        // at once, and the editor is told too.
        let _ = std::fs::remove_file(&done);
        let gone = dir.join("editor-gone");
        let editor = format!(
            "trap 'touch {}; exit 1' HUP; while :; do sleep 0.05; done",
            gone.display()
        );
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", DONE_SCRIPT, &done.to_string_lossy(), "/bin/sh", "-c"])
            .arg(&editor)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::process::Command::new("kill")
            .args(["-HUP", &child.id().to_string()])
            .status()
            .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(child.wait().unwrap().code(), Some(129));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(std::fs::read_to_string(&done).unwrap().trim(), "129");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !gone.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(gone.exists(), "the editor got no SIGHUP");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Ply installed but no plyd, or no live session: Ermine starts none and goes on to
    /// the next terminal.
    #[test]
    fn no_live_ply_session_takes_the_next_terminal() {
        let got = resolve(
            &default_cmd(),
            &linux(Some("vim")),
            &which_of(&["vim", "ply", "st", "xterm"]),
        );
        assert_eq!(got, Ok(v(&["/bin/st", "-e", "/bin/vim", "{file}"])));
        let got = resolve(
            &default_cmd(),
            &linux(Some("vim")),
            &which_of(&["vim", "ply"]),
        );
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR=vim: a terminal editor, and no terminal was found (ply: no live session; st, xterm, alacritty, kitty: not installed), xdg-open missing); set editor.command, e.g. ["xterm", "-e", "vim", "{file}"]"#.into())
        );
    }

    #[test]
    fn linux_terminals_and_their_argv() {
        for (term, prefix) in [
            ("st", &["/bin/st", "-e"][..]),
            ("xterm", &["/bin/xterm", "-e"][..]),
            ("alacritty", &["/bin/alacritty", "-e"][..]),
            ("kitty", &["/bin/kitty"][..]),
        ] {
            let which =
                move |name: &str| (name == term || name == "hx").then(|| format!("/bin/{name}"));
            let got = resolve(&default_cmd(), &linux(Some("hx -c x")), &which).unwrap();
            let mut want = v(prefix);
            want.extend(v(&["/bin/hx", "-c", "x", "{file}"]));
            assert_eq!(got, want, "{term}");
        }
    }

    /// The terminal Ermine was started from wins over the table's order, Ply's (`$PLY`)
    /// too.
    #[test]
    fn linux_term_program_is_tried_first() {
        let installed = which_of(&["vim", "st", "kitty", "ply"]);
        let mut env = linux(Some("vim"));
        env.term_program = Some("kitty".into());
        assert_eq!(
            resolve(&default_cmd(), &env, &installed).unwrap()[0],
            "/bin/kitty"
        );
        env.ply_session = Some("s".into());
        assert_eq!(
            resolve(&default_cmd(), &env, &installed).unwrap()[0],
            "/bin/kitty"
        );
        env.term_program = Some("ply".into());
        assert_eq!(
            resolve(&default_cmd(), &env, &installed).unwrap()[0],
            "/bin/ply"
        );
        env.term_program = None;
        assert_eq!(
            resolve(&default_cmd(), &env, &installed).unwrap()[0],
            "/bin/ply"
        );
    }

    /// xdg-open whose default application opens no window is not run: the error says what
    /// was tried and what to set.
    #[test]
    fn xdg_open_with_a_terminal_handler_is_an_error() {
        let mut env = linux(Some("kl"));
        env.xdg_open_unusable =
            Some("the default application for text/plain, vim.desktop, runs in a terminal".into());
        let got = resolve(&default_cmd(), &env, &which_of(&["kl", "xdg-open"]));
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR=kl: a terminal editor, and no terminal was found (ply, st, xterm, alacritty, kitty: not installed), xdg-open: the default application for text/plain, vim.desktop, runs in a terminal); set editor.command, e.g. ["xterm", "-e", "vim", "{file}"]"#.into())
        );
        // Without the finding it is tried (and recognised for the check).
        env.xdg_open_unusable = None;
        let got = resolve(&default_cmd(), &env, &which_of(&["kl", "xdg-open"])).unwrap();
        assert_eq!(got, v(&["/bin/xdg-open", "{file}"]));
        assert!(is_xdg_open(&got));
        assert!(!is_xdg_open(&v(&["/bin/open", "-W", "-n", "-t", "{file}"])));
        assert!(!is_xdg_open(&v(&["/bin/xdg-open", "--x", "{file}"])));
        // A terminal found first means the finding does not matter.
        env.xdg_open_unusable = Some("runs in a terminal".into());
        let got = resolve(
            &default_cmd(),
            &env,
            &which_of(&["kl", "xterm", "xdg-open"]),
        );
        assert_eq!(got, Ok(v(&["/bin/xterm", "-e", "/bin/kl", "{file}"])));
    }

    #[test]
    fn desktop_entries_that_open_no_window() {
        let vim = "[Desktop Entry]\nName=Vim\nExec=vim %F\nTerminal=true\nType=Application\n";
        assert_eq!(desktop_entry_problem(vim), Some("runs in a terminal"));
        let gedit = "[Desktop Entry]\nName=Text Editor\nExec=gedit %U\nTerminal=false\n";
        assert_eq!(desktop_entry_problem(gedit), None);
        assert_eq!(
            desktop_entry_problem("[Desktop Entry]\nExec=mousepad %F\n"),
            None
        );
        assert_eq!(
            desktop_entry_problem("[Desktop Entry]\nExec=x\nHidden=true\n"),
            Some("is hidden")
        );
        assert_eq!(
            desktop_entry_problem("[Desktop Entry]\nName=x\n"),
            Some("has no Exec line")
        );
        // Keys of another group (an action) do not count.
        let action = "[Desktop Entry]\nExec=gvim -f %F\n[Desktop Action new]\nTerminal=true\n";
        assert_eq!(desktop_entry_problem(action), None);
    }

    #[test]
    fn ply_session_choice() {
        let ls = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        // The window focused last wins over the session used last.
        let both = ls(r#"[
            {"name":"a","live":true,"windows_open":1,"last_used":300,"focused_at":10},
            {"name":"b","live":true,"windows_open":1,"last_used":100,"focused_at":20},
            {"name":"c","live":false,"windows_open":0,"last_used":900,"focused_at":99}
        ]"#);
        assert_eq!(ply_session(&both).as_deref(), Some("b"));
        // Ply before 3.29.0 has no focused_at: the live session used last.
        let old = ls(r#"[
            {"name":"a","live":true,"windows_open":0,"last_used":300},
            {"name":"b","live":true,"windows_open":1,"last_used":100},
            {"name":"saved","live":false,"windows_open":0,"last_used":900}
        ]"#);
        assert_eq!(ply_session(&old).as_deref(), Some("a"));
        // Nothing live: none (Ermine starts nothing).
        assert_eq!(ply_session(&ls(r#"[{"name":"saved","live":false}]"#)), None);
        assert_eq!(ply_session(&ls("[]")), None);
        assert_eq!(ply_session(&ls(r#"{"error":"x"}"#)), None);
    }
}
