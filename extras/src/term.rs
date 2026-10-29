//! Which processes `:term` starts: `terminal.command` with `{dir}`, or plyterm.
//!
//! plyterm's CLI has no working-directory option (`ply attach <name>` creates a session
//! whose first shell starts where plyd starts shells), so the default opens a window on a
//! session named after the repository and, when that session is new, types `cd DIR` into
//! it with `ply send` once `ply ls` lists it. An existing session is only attached: its
//! focused pane may be running something, and nothing is typed into it.

use std::path::Path;

/// Split a command line like a shell would, without running one: whitespace separates
/// words, `'...'` is literal, `"..."` allows `\"` and `\\`, a backslash outside quotes
/// escapes the next character.
pub fn split(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("unterminated ' quote".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => cur.push(c),
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => return Err("unterminated \" quote".into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("unterminated \" quote".into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next() {
                    cur.push(c);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

/// `terminal.command` as an argv, `{dir}` replaced in every word (no shell runs it, so
/// the directory needs no quoting).
pub fn custom_argv(command: &str, dir: &Path) -> Result<Vec<String>, String> {
    let words = split(command).map_err(|e| format!("terminal.command: {e}"))?;
    if words.is_empty() {
        return Err("terminal.command is empty".into());
    }
    let dir = dir.display().to_string();
    Ok(words.iter().map(|w| w.replace("{dir}", &dir)).collect())
}

/// A plyterm session name for a repository: `ply attach` takes any word, keep it to one.
pub fn session_name(repo: &str) -> String {
    let name: String = repo
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    if name.is_empty() { "repo".into() } else { name }
}

/// The argv that opens a plyterm window on `session`: through Plyterm.app when it is
/// installed (what `ply` itself does when typed in a shell), else `ply attach` (started
/// detached by the caller).
pub fn ply_attach_argv(app: Option<&Path>, ply: &str, session: &str) -> Vec<String> {
    match app {
        Some(app) => vec![
            "/usr/bin/open".into(),
            "-na".into(),
            app.display().to_string(),
            "--args".into(),
            "attach".into(),
            session.into(),
        ],
        None => vec![ply.into(), "attach".into(), session.into()],
    }
}

/// The `cd` line typed into a new session's shell (POSIX single quotes).
pub fn cd_line(dir: &Path) -> String {
    format!("cd '{}'", dir.display().to_string().replace('\'', r"'\''"))
}

/// The session names in `ply ls` output (`* name` for attached ones, `  name` otherwise).
pub fn parse_ply_ls(out: &str) -> Vec<String> {
    out.lines()
        .map(|l| l.trim_start_matches("* ").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting() {
        assert_eq!(split("a b  c").unwrap(), ["a", "b", "c"]);
        assert_eq!(split("  ").unwrap(), Vec::<String>::new());
        assert_eq!(
            split("open -na 'My Term.app'").unwrap(),
            ["open", "-na", "My Term.app"]
        );
        assert_eq!(
            split(r#"x "a \"q\" b" c\ d"#).unwrap(),
            ["x", r#"a "q" b"#, "c d"]
        );
        assert_eq!(split("--dir={dir}").unwrap(), ["--dir={dir}"]);
        assert_eq!(split("''").unwrap(), [""]);
        assert!(split("'open").is_err());
        assert!(split("\"open").is_err());
    }

    #[test]
    fn custom_command() {
        let dir = Path::new("/home/u/source/my repo");
        assert_eq!(
            custom_argv("open -na Ghostty.app --args --working-directory={dir}", dir).unwrap(),
            [
                "open",
                "-na",
                "Ghostty.app",
                "--args",
                "--working-directory=/home/u/source/my repo"
            ]
        );
        assert_eq!(
            custom_argv("kitty --directory {dir}", dir).unwrap(),
            ["kitty", "--directory", "/home/u/source/my repo"]
        );
        assert!(custom_argv("", dir).is_err());
        assert!(custom_argv("'x", dir).is_err());
    }

    #[test]
    fn plyterm() {
        assert_eq!(session_name("ermine"), "ermine");
        assert_eq!(session_name("a b/c"), "a-b-c");
        assert_eq!(session_name(""), "repo");
        assert_eq!(
            ply_attach_argv(Some(Path::new("/Applications/Plyterm.app")), "ply", "r"),
            [
                "/usr/bin/open",
                "-na",
                "/Applications/Plyterm.app",
                "--args",
                "attach",
                "r"
            ]
        );
        assert_eq!(
            ply_attach_argv(None, "/u/.local/bin/ply", "r"),
            ["/u/.local/bin/ply", "attach", "r"]
        );
        assert_eq!(cd_line(Path::new("/a/it's")), r"cd '/a/it'\''s'");
        assert_eq!(
            parse_ply_ls("* default\n  ermine\n\n"),
            ["default", "ermine"]
        );
    }
}
