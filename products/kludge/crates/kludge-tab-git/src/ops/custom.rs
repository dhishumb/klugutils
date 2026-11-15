//! Custom commands (`[git] commands`): a plain key runs a shell command
//! with `{sha}` / `{branch}` / `{file}` filled in from the Log / Branches
//! / Status cursors. A command is live in the panes its placeholders
//! name (every list pane when it names none); its key is checked against
//! the built-ins of those panes at load, and a collision is reported and
//! skipped. Output goes to a read-only viewer popup.

use std::{path::Path, process::Stdio};

use kludge_config::GitCommand;

use super::sh_quote;
use crate::git::cmd::spawn_cmd;

/// The placeholders a command uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub sha: bool,
    pub branch: bool,
    pub file: bool,
}

impl Needs {
    /// Which placeholders `command` names.
    pub fn of(command: &str) -> Needs {
        Needs {
            sha: command.contains("{sha}"),
            branch: command.contains("{branch}"),
            file: command.contains("{file}"),
        }
    }

    /// No placeholder: live in every list pane.
    pub fn none(self) -> bool {
        !(self.sha || self.branch || self.file)
    }
}

/// A validated command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Custom {
    pub key: char,
    pub name: String,
    pub command: String,
    pub confirm: bool,
    pub needs: Needs,
}

/// Keep the commands whose key is one plain character, not `Space`, not
/// a built-in where the command is live (`reserved(needs)` returns the
/// keys taken there) and not taken by an earlier command. The rest are
/// reported, one line each.
pub fn validate(
    cmds: &[GitCommand],
    reserved: impl Fn(Needs) -> String,
) -> (Vec<Custom>, Vec<String>) {
    let mut ok: Vec<Custom> = Vec::new();
    let mut problems = Vec::new();
    for c in cmds {
        let label = if c.name.is_empty() {
            c.command.clone()
        } else {
            c.name.clone()
        };
        let mut chars = c.key.chars();
        let (Some(key), None) = (chars.next(), chars.next()) else {
            problems.push(format!(
                "[git] commands: key {:?} ({label}) is not one character - skipped",
                c.key
            ));
            continue;
        };
        if c.command.trim().is_empty() {
            problems.push(format!(
                "[git] commands: `{key}` ({label}) has no command - skipped"
            ));
            continue;
        }
        let needs = Needs::of(&c.command);
        if key == ' ' || !key.is_ascii_graphic() {
            problems.push(format!(
                "[git] commands: key {key:?} ({label}) is not a plain printable key - skipped"
            ));
            continue;
        }
        if reserved(needs).contains(key) {
            problems.push(format!(
                "[git] commands: `{key}` ({label}) collides with a built-in key - skipped"
            ));
            continue;
        }
        if let Some(prev) = ok.iter().find(|o| o.key == key) {
            problems.push(format!(
                "[git] commands: `{key}` ({label}) is taken by {} - skipped",
                prev.name
            ));
            continue;
        }
        ok.push(Custom {
            key,
            name: label,
            command: c.command.clone(),
            confirm: c.confirm,
            needs,
        });
    }
    (ok, problems)
}

/// The values the placeholders take (`None`: nothing under that cursor).
#[derive(Clone, Debug, Default)]
pub struct Values {
    pub sha: Option<String>,
    pub branch: Option<String>,
    pub file: Option<String>,
}

/// `command` with each placeholder replaced by its shell-quoted value;
/// an error names the one with no value.
pub fn expand(command: &str, v: &Values) -> Result<String, String> {
    let mut out = command.to_string();
    for (ph, val, what) in [
        ("{sha}", &v.sha, "a commit in Log"),
        ("{branch}", &v.branch, "a branch in Branches"),
        ("{file}", &v.file, "a file in Status"),
    ] {
        if !out.contains(ph) {
            continue;
        }
        let Some(val) = val else {
            return Err(format!("{ph} needs {what}"));
        };
        out = out.replace(ph, &sh_quote(val));
    }
    Ok(out)
}

/// Run `command` with `sh -c` in `repo` (the session's child env, a
/// 120 s limit): stdout and stderr together, `Err` with them and the
/// exit status on a failure.
pub async fn run(repo: &Path, command: &str) -> Result<String, String> {
    let out = spawn_cmd("sh")
        .arg("-c")
        .arg(command)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(120), out)
        .await
        .map_err(|_| "timed out after 120s".to_string())?
        .map_err(|e| format!("spawn sh: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!(
            "{text}{}[exit {}]",
            if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            },
            out.status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".into())
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    fn cmd(key: &str, name: &str, command: &str) -> GitCommand {
        GitCommand {
            key: key.into(),
            name: name.into(),
            command: command.into(),
            confirm: false,
        }
    }

    #[test]
    fn validation_reports_collisions_and_keeps_the_rest() {
        let cmds = [
            cmd("x", "show", "git show {sha}"),
            cmd("c", "clash", "echo {sha}"),
            cmd("xx", "long", "echo"),
            cmd(" ", "space", "echo"),
            cmd("x", "dup", "echo {file}"),
            cmd("e", "", "echo {branch} {file}"),
        ];
        let (ok, problems) = validate(&cmds, |n| {
            let mut r = String::from("qi");
            if n.sha || n.none() {
                r.push('c');
            }
            r
        });
        let keys: Vec<char> = ok.iter().map(|c| c.key).collect();
        assert_eq!(keys, ['x', 'e']);
        assert_eq!(ok[1].name, "echo {branch} {file}");
        assert!(ok[1].needs.branch && ok[1].needs.file && !ok[1].needs.sha);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].contains("`c` (clash) collides with a built-in"));
        assert!(problems[1].contains("not one character"));
        assert!(problems[2].contains("not a plain printable key"));
        assert!(problems[3].contains("taken by show"));
    }

    #[test]
    fn every_placeholder_expands_quoted() {
        let v = Values {
            sha: Some("abc".into()),
            branch: Some("feat/x".into()),
            file: Some("it's.txt".into()),
        };
        assert_eq!(
            expand("echo {sha} {branch} {file}", &v).unwrap(),
            "echo 'abc' 'feat/x' 'it'\\''s.txt'"
        );
        let e = expand("echo {file}", &Values::default()).unwrap_err();
        assert!(e.contains("a file in Status"), "{e}");
    }

    #[test]
    fn run_keeps_both_streams_and_the_exit_status() {
        let d = dir("custom-run");
        let rt = rt();
        assert_eq!(
            rt.block_on(run(&d, "echo out; echo err >&2")).unwrap(),
            "out\nerr\n"
        );
        let e = rt.block_on(run(&d, "echo no; exit 3")).unwrap_err();
        assert_eq!(e, "no\n[exit 3]");
        let _ = std::fs::remove_dir_all(d);
    }
}
