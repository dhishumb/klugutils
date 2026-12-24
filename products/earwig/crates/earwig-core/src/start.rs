//! Starting a program in a project folder from a typed command line, as a
//! terminal in that folder would (the window's "Run a command", `:run`).
//!
//! - The line is split into words as a POSIX shell splits them (quotes,
//!   backslashes, a leading `~/`) and the program is started directly, as
//!   `earwig run` and "Restart under earwig" start theirs, so earwig's
//!   helpers reach it the same way (macOS drops `DYLD_*` variables at
//!   `/bin/sh`, a protected program). A line that needs a shell (a pipe,
//!   `&&`, a redirection, `$VAR`, a pattern) goes through `/bin/sh -c`
//!   and [`StartPlan::shell`] says why.
//! - Leading `NAME=value` words are set for that run only, as a shell sets
//!   them, and the program's command line does not carry them. A key is a
//!   secret only by its name ([`crate::overview::is_secret_env`]: TOKEN,
//!   SECRET, PASSWORD, `*_KEY`, …): such a value is never shown, logged,
//!   put in a title or written anywhere ([`StartPlan::display`] has
//!   `NAME=…`, [`StartPlan::remembered`] leaves the word out and
//!   [`StartPlan::names`] keeps its name as a hint). Any other assignment
//!   (`AWS_ENDPOINT_URL=http://127.0.0.1:5005`) is shown and remembered as
//!   typed. The `Debug` of [`Typed`] and [`StartPlan`] lists names only.
//!   `$NAME` and `${NAME}` in a value are read from the environment
//!   (`PATH=$PATH:bin`).
//! - Nothing is created: a folder that does not exist is refused
//!   ([`resolve_folder`]).

use std::path::{Path, PathBuf};

use crate::inproc::resolve_program;

/// Why a line goes through `/bin/sh -c`.
const WHY_OPERATOR: &str = "it has a pipe, a list or a redirection";
const WHY_VARIABLE: &str = "it reads a variable or runs a substitution";
const WHY_PATTERN: &str = "it has a file pattern";
const WHY_COMMENT: &str = "it has a comment";
const WHY_TILDE: &str = "it names another user's home (~user)";

/// A typed command line, split.
#[derive(Clone, PartialEq, Eq)]
pub struct Typed {
    /// The leading `NAME=value` words (values unquoted and expanded).
    assignments: Vec<(String, String)>,
    /// Those words as typed, in the same order.
    raw: Vec<String>,
    /// The program and its arguments, unquoted.
    pub words: Vec<String>,
    /// The line after the assignments, as typed.
    pub command: String,
    /// Why it needs a shell, when it does.
    pub shell: Option<&'static str>,
}

impl Typed {
    /// The names of the leading assignments, in order.
    pub fn names(&self) -> Vec<String> {
        self.assignments.iter().map(|(k, _)| k.clone()).collect()
    }
}

impl std::fmt::Debug for Typed {
    // Names only: a value never reaches a log through Debug.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typed")
            .field("names", &self.names())
            .field("words", &self.words)
            .field("shell", &self.shell)
            .finish()
    }
}

/// A shell variable name: a letter or `_`, then letters, digits, `_`.
pub fn is_name(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn lookup(env: &[(String, String)], k: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.clone())
}

/// `NAME` when `raw` (a word so far) starts `NAME=`.
fn assignment_name(raw: &str) -> Option<&str> {
    raw.split_once('=').map(|(n, _)| n).filter(|n| is_name(n))
}

/// Split `line` into its leading assignments and its words. `env` gives
/// `HOME` for `~/` and the values `$NAME` reads inside an assignment.
/// Errors name no value.
pub fn parse(line: &str, env: &[(String, String)]) -> Result<Typed, String> {
    let cs: Vec<(usize, char)> = line.char_indices().collect();
    let at = |i: usize| cs.get(i).map(|c| c.1);
    let byte = |i: usize| cs.get(i).map_or(line.len(), |c| c.0);
    let mut i = 0;
    let mut assignments: Vec<(String, String)> = Vec::new();
    let mut raws: Vec<String> = Vec::new();
    let mut words = Vec::new();
    let mut command_at: Option<usize> = None;
    let mut shell: Option<&'static str> = None;
    loop {
        while at(i).is_some_and(|c| c == ' ' || c == '\t') {
            i += 1;
        }
        let Some(first) = at(i) else { break };
        let start = byte(i);
        let assigning = command_at.is_none();
        let mut text = String::new();
        if first == '~' {
            match at(i + 1) {
                None | Some(' ' | '\t' | '/') => {
                    match lookup(env, "HOME").filter(|h| !h.is_empty()) {
                        Some(h) => text.push_str(&h),
                        None => text.push('~'),
                    }
                    i += 1;
                }
                _ => {
                    shell.get_or_insert(WHY_TILDE);
                }
            }
        } else if first == '#' {
            shell.get_or_insert(WHY_COMMENT);
        }
        // In an assignment's value (`NAME=` typed so far, before any
        // command word): `$NAME` is read here, not by a shell.
        let in_value = |i: usize| assigning && assignment_name(&line[start..byte(i)]).is_some();
        let value_error = |i: usize, what: &str| {
            let name = assignment_name(&line[start..byte(i)]).unwrap_or("");
            format!("{name}=…: {what} in a value is not supported here; type the value itself")
        };
        while let Some(c) = at(i) {
            if c == ' ' || c == '\t' {
                break;
            }
            match c {
                '\\' => {
                    match at(i + 1) {
                        Some('\n') => {}
                        Some(n) => text.push(n),
                        None => text.push('\\'),
                    }
                    i += 2;
                }
                '\'' => {
                    i += 1;
                    loop {
                        match at(i) {
                            None => return Err("a ' is not closed".into()),
                            Some('\'') => break,
                            Some(c) => text.push(c),
                        }
                        i += 1;
                    }
                    i += 1;
                }
                '"' => {
                    i += 1;
                    loop {
                        match at(i) {
                            None => return Err("a \" is not closed".into()),
                            Some('"') => break,
                            Some('\\') if matches!(at(i + 1), Some('$' | '`' | '"' | '\\')) => {
                                text.push(at(i + 1).unwrap_or('\\'));
                                i += 1;
                            }
                            Some('$') if in_value(i) => {
                                i = expand(&cs, i, line, env, &assignments, &mut text).ok_or_else(
                                    || value_error(i, "$( or ${…} with more than a name"),
                                )?;
                                continue;
                            }
                            Some('`') if in_value(i) => return Err(value_error(i, "`")),
                            Some(c @ ('$' | '`')) => {
                                shell.get_or_insert(WHY_VARIABLE);
                                text.push(c);
                            }
                            Some(c) => text.push(c),
                        }
                        i += 1;
                    }
                    i += 1;
                }
                '$' if in_value(i) => {
                    i = expand(&cs, i, line, env, &assignments, &mut text)
                        .ok_or_else(|| value_error(i, "$( or ${…} with more than a name"))?;
                }
                '`' if in_value(i) => return Err(value_error(i, "`")),
                '|' | '&' | ';' | '<' | '>' | '(' | ')' | '\n' if in_value(i) => {
                    return Err(value_error(i, "an unquoted | & ; < > ( )"));
                }
                '$' | '`' => {
                    shell.get_or_insert(WHY_VARIABLE);
                    text.push(c);
                    i += 1;
                }
                '|' | '&' | ';' | '<' | '>' | '(' | ')' | '\n' => {
                    shell.get_or_insert(WHY_OPERATOR);
                    text.push(c);
                    i += 1;
                }
                '*' | '?' | '[' if !in_value(i) => {
                    shell.get_or_insert(WHY_PATTERN);
                    text.push(c);
                    i += 1;
                }
                c => {
                    text.push(c);
                    i += 1;
                }
            }
        }
        let raw = &line[start..byte(i)];
        match assignment_name(raw).filter(|_| assigning) {
            Some(name) => {
                // The name has no quote in it: the value is what follows.
                let value = text.get(name.len() + 1..).unwrap_or("").to_string();
                if let Some(k) = assignments.iter().position(|(n, _)| n == name) {
                    assignments.remove(k);
                    raws.remove(k);
                }
                assignments.push((name.to_string(), value));
                raws.push(raw.to_string());
            }
            None => {
                command_at.get_or_insert(start);
                words.push(text);
            }
        }
    }
    let Some(from) = command_at else {
        return Err(if assignments.is_empty() {
            "no command: type one".into()
        } else {
            format!(
                "nothing to run after {}",
                assignments
                    .iter()
                    .map(|(n, _)| format!("{n}=…"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        });
    };
    Ok(Typed {
        assignments,
        raw: raws,
        words,
        command: line[from..].trim().to_string(),
        shell,
    })
}

/// `$NAME` or `${NAME}` at `cs[i]` (a `$`) into `out`, from the
/// assignments so far, then `env`. The index after it; `None` for what
/// only a shell can do (`$(…)`, `${NAME:-x}`). A `$` before nothing
/// name-like is a `$`.
fn expand(
    cs: &[(usize, char)],
    i: usize,
    line: &str,
    env: &[(String, String)],
    assigned: &[(String, String)],
    out: &mut String,
) -> Option<usize> {
    let at = |j: usize| cs.get(j).map(|c| c.1);
    let byte = |j: usize| cs.get(j).map_or(line.len(), |c| c.0);
    let get = |k: &str| lookup(assigned, k).or_else(|| lookup(env, k));
    match at(i + 1) {
        Some('(') => None,
        Some('{') => {
            let mut j = i + 2;
            while at(j).is_some_and(|c| c != '}') {
                j += 1;
            }
            at(j)?;
            let name = &line[byte(i + 2)..byte(j)];
            if !is_name(name) {
                return None;
            }
            out.push_str(&get(name).unwrap_or_default());
            Some(j + 1)
        }
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = i + 1;
            while at(j).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                j += 1;
            }
            out.push_str(&get(&line[byte(i + 1)..byte(j)]).unwrap_or_default());
            Some(j)
        }
        _ => {
            out.push('$');
            Some(i + 1)
        }
    }
}

/// A folder typed or picked in the run box, made absolute: `~` and `~/…`
/// expand with `home`. A relative path, a path that does not exist and a
/// file are refused, with a plain reason; nothing is created.
pub fn resolve_folder(text: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("no folder: type one (~ works) or pick one with ⏷".into());
    }
    let p = match (t.strip_prefix('~'), home) {
        (Some(""), Some(h)) => h.to_path_buf(),
        (Some(rest), Some(h)) if rest.starts_with('/') => h.join(rest.trim_start_matches('/')),
        (Some(_), _) => return Err(format!("{t}: give the folder as ~/… or a full path")),
        (None, _) => PathBuf::from(t),
    };
    if !p.is_absolute() {
        return Err(format!("{t}: give the folder as ~/… or a full path"));
    }
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => Ok(std::fs::canonicalize(&p).unwrap_or(p)),
        Ok(_) => Err(format!("{t}: not a folder")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{t}: no such folder (nothing was created)"))
        }
        Err(e) => Err(format!("{t}: {e}")),
    }
}

/// What starting a typed line in a folder will do.
#[derive(Clone)]
pub struct StartPlan {
    pub folder: PathBuf,
    /// The program, absolute (`/bin/sh` when [`StartPlan::shell`]).
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The whole environment it starts with (values: never shown).
    pub(crate) env: Vec<(String, String)>,
    /// The line after the leading assignments, as typed.
    pub command: String,
    /// The leading assignments in order: the name, and the word as typed
    /// when the name is not a secret's (`None`: shown as `NAME=…`).
    pub lead: Vec<(String, Option<String>)>,
    /// The secret-named assignments' names (a hint for next time: their
    /// values are never kept).
    pub names: Vec<String>,
    /// Why it goes through `/bin/sh -c`, when it does.
    pub shell: Option<&'static str>,
}

impl std::fmt::Debug for StartPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartPlan")
            .field("folder", &self.folder)
            .field("program", &self.program)
            .field("args", &self.args)
            .field("names", &self.names)
            .field("env", &format_args!("[{} variables]", self.env.len()))
            .field("shell", &self.shell)
            .finish()
    }
}

impl StartPlan {
    /// The line to show: secret-named assignments as `NAME=…`, the others
    /// as typed, then the command.
    pub fn display(&self) -> String {
        let mut out: Vec<String> = self
            .lead
            .iter()
            .map(|(n, raw)| raw.clone().unwrap_or_else(|| format!("{n}=…")))
            .collect();
        out.push(self.command.clone());
        out.join(" ")
    }

    /// What the window may remember: the assignments whose names are not
    /// secrets', as typed, then the command (a secret-named one is left
    /// out; [`StartPlan::names`] has its name).
    pub fn remembered(&self) -> String {
        let mut out: Vec<String> = self.lead.iter().filter_map(|(_, r)| r.clone()).collect();
        out.push(self.command.clone());
        out.join(" ")
    }

    /// The names of the environment it starts with.
    pub fn env_names(&self) -> Vec<String> {
        self.env.iter().map(|(k, _)| k.clone()).collect()
    }

    /// Does an argument look like it carries a secret (`--token=…`,
    /// `API_KEY=…` after the program)? Such a line is not remembered.
    pub fn has_secret_argument(&self) -> bool {
        let words: Vec<&str> = if self.shell.is_some() {
            self.command.split_whitespace().collect()
        } else {
            self.args.iter().map(String::as_str).collect()
        };
        words.iter().any(|w| {
            w.split_once('=').is_some_and(|(k, v)| {
                let k = k.trim_start_matches('-');
                !k.is_empty() && !v.is_empty() && crate::overview::is_secret_env(k)
            })
        })
    }
}

/// Plan starting `line` in `folder` (an existing folder, from
/// [`resolve_folder`]) with `base` as the environment before the line's
/// own assignments. The program is found on the resulting `PATH` (a
/// relative path: from `folder`).
pub fn plan(folder: &Path, line: &str, base: Vec<(String, String)>) -> Result<StartPlan, String> {
    let typed = parse(line, &base)?;
    let mut env = base;
    for (k, v) in &typed.assignments {
        env.retain(|(n, _)| n != k);
        env.push((k.clone(), v.clone()));
    }
    let (program, args) = match typed.shell {
        Some(_) => (
            PathBuf::from("/bin/sh"),
            vec!["-c".to_string(), typed.command.clone()],
        ),
        None => {
            let first = &typed.words[0];
            let path = lookup(&env, "PATH");
            let found = resolve_program(first, path.as_deref(), Some(folder)).ok_or_else(|| {
                if first.contains('/') {
                    format!("{first}: no such program in {}", folder.display())
                } else {
                    format!("{first}: not found on PATH")
                }
            })?;
            (found, typed.words[1..].to_vec())
        }
    };
    Ok(StartPlan {
        folder: folder.to_path_buf(),
        program,
        args,
        env,
        command: typed.command.clone(),
        lead: typed
            .assignments
            .iter()
            .zip(&typed.raw)
            .map(|((n, _), raw)| {
                let secret = crate::overview::is_secret_env(n);
                (n.clone(), (!secret).then(|| raw.clone()))
            })
            .collect(),
        names: typed
            .names()
            .into_iter()
            .filter(|n| crate::overview::is_secret_env(n))
            .collect(),
        shell: typed.shell,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Vec<(String, String)> {
        vec![
            ("HOME".into(), "/home/me".into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]
    }

    fn p(line: &str) -> Typed {
        parse(line, &env()).unwrap()
    }

    #[test]
    fn words_split_as_a_shell_splits_them() {
        let t = p(r#"uv run  server.py --name 'a b' "c \"d\"" e\ f ~/x ~ a~b"#);
        assert_eq!(
            t.words,
            [
                "uv",
                "run",
                "server.py",
                "--name",
                "a b",
                "c \"d\"",
                "e f",
                "/home/me/x",
                "/home/me",
                "a~b"
            ]
        );
        assert_eq!(t.shell, None);
        assert!(t.names().is_empty());
        assert_eq!(t.command, t.command.trim());
    }

    #[test]
    fn leading_assignments_are_the_environment_and_leave_the_command() {
        let t = p(
            "AWS_PROFILE=dev TOKEN='s3 cr3t' PATH=$PATH:/opt/x X=${HOME}/y uv run server.py --port 8001",
        );
        assert_eq!(t.names(), ["AWS_PROFILE", "TOKEN", "PATH", "X"]);
        assert_eq!(t.command, "uv run server.py --port 8001");
        assert_eq!(t.words[0], "uv");
        assert_eq!(lookup(&t.assignments, "TOKEN").as_deref(), Some("s3 cr3t"));
        assert_eq!(
            lookup(&t.assignments, "PATH").as_deref(),
            Some("/usr/bin:/bin:/opt/x")
        );
        assert_eq!(lookup(&t.assignments, "X").as_deref(), Some("/home/me/y"));
        // A later NAME=value is an argument, not the environment.
        let t = p("A=1 env B=2");
        assert_eq!(t.names(), ["A"]);
        assert_eq!(t.words, ["env", "B=2"]);
        // A quoted name is not an assignment.
        assert_eq!(p("'A'=1 x").words[0], "A=1");
        // Debug shows names, never a value.
        let d = format!("{:?}", p("TOKEN=hunter2 run"));
        assert!(d.contains("TOKEN") && !d.contains("hunter2"), "{d}");
    }

    #[test]
    fn what_only_a_shell_does_goes_through_one() {
        for (line, why) in [
            ("npm run build && npm start", WHY_OPERATOR),
            ("./serve | tee log", WHY_OPERATOR),
            ("./serve > out.log", WHY_OPERATOR),
            ("echo $HOME", WHY_VARIABLE),
            ("echo \"$(date)\"", WHY_VARIABLE),
            ("ls *.py", WHY_PATTERN),
            ("run # note", WHY_COMMENT),
            ("ls ~root", WHY_TILDE),
        ] {
            assert_eq!(p(line).shell, Some(why), "{line}");
        }
        // Quoted, they are plain characters.
        assert_eq!(p("echo '$HOME | *'").shell, None);
        // The command a shell gets leaves the assignments out.
        let t = p("TOKEN=x ./serve | tee log");
        assert_eq!(t.command, "./serve | tee log");
    }

    #[test]
    fn bad_lines_say_why_without_a_value() {
        for (line, says) in [
            ("echo 'open", "' is not closed"),
            ("echo \"open", "\" is not closed"),
            ("", "no command"),
            ("   ", "no command"),
            ("TOKEN=hunter2", "nothing to run after TOKEN=…"),
            ("TOKEN=$(cat f) run", "TOKEN=…: $( or"),
            ("TOKEN=`cat f` run", "TOKEN=…: `"),
            ("TOKEN=a|b run", "TOKEN=…: an unquoted"),
        ] {
            let e = parse(line, &env()).unwrap_err();
            assert!(e.contains(says), "{line:?}: {e}");
            assert!(!e.contains("hunter2") && !e.contains("cat f"), "{e}");
        }
    }

    #[test]
    fn folders_are_refused_plainly_and_never_made() {
        let dir = std::env::temp_dir().join(format!("earwig-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home/src/app")).unwrap();
        std::fs::write(dir.join("file"), "x").unwrap();
        let home = dir.join("home");
        let canon = std::fs::canonicalize(dir.join("home/src/app")).unwrap();
        assert_eq!(resolve_folder("~/src/app", Some(&home)), Ok(canon.clone()));
        assert_eq!(
            resolve_folder(&format!(" {} ", canon.display()), None),
            Ok(canon.clone())
        );
        assert_eq!(
            resolve_folder("~", Some(&home)),
            Ok(std::fs::canonicalize(&home).unwrap())
        );
        let missing = dir.join("nope/deeper");
        let e = resolve_folder(missing.to_str().unwrap(), None).unwrap_err();
        assert!(e.ends_with("no such folder (nothing was created)"), "{e}");
        assert!(!dir.join("nope").exists(), "nothing created");
        assert!(
            resolve_folder(dir.join("file").to_str().unwrap(), None)
                .unwrap_err()
                .ends_with("not a folder")
        );
        assert!(resolve_folder("src/app", Some(&home)).is_err());
        assert!(resolve_folder("~other/x", Some(&home)).is_err());
        assert!(resolve_folder("", Some(&home)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plan_finds_the_program_on_the_lines_path_and_shows_no_value() {
        let dir = std::env::temp_dir().join(format!("earwig-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let tool = dir.join("bin/tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let base = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        // Not on the base PATH; on the line's own.
        assert_eq!(
            plan(&dir, "tool", base.clone()).unwrap_err(),
            "tool: not found on PATH"
        );
        let line = format!(
            "SECRET_TOKEN=hunter2 PATH={}/bin:$PATH tool --x 1",
            dir.display()
        );
        let pl = plan(&dir, &line, base.clone()).unwrap();
        assert_eq!(pl.program, tool);
        assert_eq!(pl.args, ["--x", "1"]);
        assert_eq!(pl.command, "tool --x 1");
        // A key is a secret only by its name: PATH is shown and kept as
        // typed, SECRET_TOKEN's value never.
        assert_eq!(
            pl.display(),
            format!("SECRET_TOKEN=… PATH={}/bin:$PATH tool --x 1", dir.display())
        );
        assert_eq!(
            pl.remembered(),
            format!("PATH={}/bin:$PATH tool --x 1", dir.display())
        );
        assert_eq!(pl.names, ["SECRET_TOKEN"]);
        assert!(pl.env_names().contains(&"SECRET_TOKEN".to_string()));
        assert!(!format!("{pl:?}").contains("hunter2"));
        assert!(!pl.display().contains("hunter2"));
        assert!(!pl.remembered().contains("hunter2"));
        // The user's case: an endpoint is not a secret, an API key is.
        let pl = plan(
            &dir,
            "AWS_ENDPOINT_URL=http://127.0.0.1:5005 OPENAI_API_KEY='sk x' DB_PASSWORD=pw ./bin/tool",
            base.clone(),
        )
        .unwrap();
        assert_eq!(
            pl.remembered(),
            "AWS_ENDPOINT_URL=http://127.0.0.1:5005 ./bin/tool"
        );
        assert_eq!(
            pl.display(),
            "AWS_ENDPOINT_URL=http://127.0.0.1:5005 OPENAI_API_KEY=… DB_PASSWORD=… ./bin/tool"
        );
        assert_eq!(pl.names, ["OPENAI_API_KEY", "DB_PASSWORD"]);
        // Relative to the folder.
        let pl = plan(&dir, "./bin/tool", base.clone()).unwrap();
        assert_eq!(pl.program, dir.join("./bin/tool"));
        assert!(plan(&dir, "./bin/none", base.clone()).is_err());
        // Through a shell: the line after the assignments only.
        let pl = plan(&dir, "SECRET_TOKEN=hunter2 tool | cat", base).unwrap();
        assert_eq!(pl.program, PathBuf::from("/bin/sh"));
        assert_eq!(pl.args, ["-c", "tool | cat"]);
        assert_eq!(pl.shell, Some(WHY_OPERATOR));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn secret_looking_arguments_are_noticed() {
        let base = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let dir = std::env::temp_dir();
        let has = |line: &str| {
            plan(&dir, line, base.clone())
                .unwrap()
                .has_secret_argument()
        };
        assert!(has("env --token=abc"));
        assert!(has("env API_KEY=abc"));
        assert!(has("env --password=x | cat"));
        assert!(!has("env --port=8001"));
        assert!(!has("SECRET_TOKEN=x env --port=8001"));
        assert!(!has("env --token"));
    }
}
