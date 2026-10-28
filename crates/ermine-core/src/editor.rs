//! Which program `editor.command` runs (`config-edit`, `edit-text`, `edit-url`).
//!
//! qutebrowser's default, `gvim -f {file} ...`, is missing on most machines. While the
//! setting is still at that default, Ermine looks for an editor instead: `$VISUAL`, then
//! `$EDITOR`; a GUI editor gets its wait flag, a terminal editor runs in a terminal found on
//! the system; then gvim itself; then the platform's "open with the text editor" launcher.
//! A command the user set is run as given. Pure: the shell supplies the environment and the
//! `which` lookup, so every branch is unit-tested here.

use crate::split::split;

/// What resolution reads from the environment.
#[derive(Debug, Clone, Default)]
pub struct EditorEnv {
    pub visual: Option<String>,
    pub editor: Option<String>,
    /// `$TERM_PROGRAM` of the terminal Ermine was started from, if any.
    pub term_program: Option<String>,
    pub macos: bool,
}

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
    /// `$TERM_PROGRAM` value of this terminal.
    term_program: &'static str,
    /// What `which` must find: a program name, or an app bundle path on macOS.
    probe: &'static str,
    macos: bool,
    /// Argv before the editor's own argv; `{probe}` is the found path.
    prefix: &'static [&'static str],
}

/// Only terminals whose argv was verified on a real machine are listed (2026-10-28, macOS
/// 27, Ghostty 1.4.0: `open -W` returns when the editor exits, because the instance quits
/// with its last window). kitty, WezTerm, Alacritty and Ghostty on Linux were not
/// installed anywhere they could be checked; plyterm has no CLI that runs a command.
const TERMINALS: &[Terminal] = &[Terminal {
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
        "-e",
    ],
}];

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
    let example = r#"set editor.command, e.g. ["zed", "--wait", "{file}"]"#;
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
    if let Some(path) = which(fallback[0]) {
        return Ok(std::iter::once(path)
            .chain(fallback[1..].iter().map(|s| s.to_string()))
            .collect());
    }
    Err(format!("no editor found ({}); {example}", why.join(", ")))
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
    let terminal = terminal(env, which).ok_or("a terminal editor, and no terminal was found")?;
    Ok(terminal.into_iter().chain(argv).collect())
}

/// The prefix that runs a command in a new terminal window: `$TERM_PROGRAM`'s terminal
/// first, then the table's order.
fn terminal(env: &EditorEnv, which: &dyn Fn(&str) -> Option<String>) -> Option<Vec<String>> {
    let preferred = env.term_program.as_deref().unwrap_or("").to_lowercase();
    let mut candidates: Vec<&Terminal> =
        TERMINALS.iter().filter(|t| t.macos == env.macos).collect();
    candidates.sort_by_key(|t| t.term_program != preferred);
    candidates.into_iter().find_map(|t| {
        let probe = which(t.probe)?;
        let mut argv = vec![];
        for part in t.prefix {
            if *part == "{probe}" {
                argv.push(probe.clone());
            } else if argv.is_empty() {
                // The launcher itself (`open`) goes through `which` too.
                argv.push(which(part)?);
            } else {
                argv.push(part.to_string());
            }
        }
        Some(argv)
    })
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
            term_program: None,
            macos: true,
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
                "-e",
                "/bin/nvim",
                "{file}"
            ]))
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
        assert_eq!(got.unwrap()[7..], v(&["/bin/hx", "{file}"]));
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
        let linux = EditorEnv {
            macos: false,
            ..mac(None, None)
        };
        let got = resolve(&default_cmd(), &linux, &which_of(&[]));
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR unset); set editor.command, e.g. ["zed", "--wait", "{file}"]"#.into())
        );
        let linux = EditorEnv {
            macos: false,
            ..mac(None, Some("nvim"))
        };
        let got = resolve(&default_cmd(), &linux, &which_of(&["nvim"]));
        assert_eq!(
            got,
            Err(r#"no editor found (gvim missing, $EDITOR=nvim: a terminal editor, and no terminal was found); set editor.command, e.g. ["zed", "--wait", "{file}"]"#.into())
        );
    }
}
