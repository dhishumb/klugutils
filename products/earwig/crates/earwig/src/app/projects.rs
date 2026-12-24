//! The project folders the window started programs in, and the last few
//! commands of each: `projects.json` in earwig's state folder (state, not
//! a setting), so the run box offers the folder again and fills in its
//! last command.
//!
//! - Bounded: [`MAX_FOLDERS`] folders, [`MAX_COMMANDS`] commands each
//!   (newest first), a command cut at [`MAX_COMMAND_CHARS`]; a folder not
//!   used for [`FORGET_AFTER`] is dropped when the file is read or
//!   written.
//! - Nothing secret: a command is kept without its leading `NAME=value`
//!   words, whose names alone are kept (a hint); a line whose arguments
//!   look like they carry a secret (`--token=…`) is not kept at all.
//! - Nothing held over a day: the list is read when the run box needs it
//!   and let go after [`UNUSED`] untouched ([`Projects::sweep`]).
//! - Never in the project folder: only earwig's state folder is written.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use earwig_ui::RunBefore;

pub(crate) const MAX_FOLDERS: usize = 20;
pub(crate) const MAX_COMMANDS: usize = 5;
pub(crate) const MAX_COMMAND_CHARS: usize = 2000;
/// A folder unused this long is forgotten.
pub(crate) const FORGET_AFTER: Duration = Duration::from_secs(90 * 24 * 3600);
/// The list in memory is let go after this long untouched.
pub(crate) const UNUSED: Duration = Duration::from_secs(24 * 3600);
/// The file's name in earwig's state folder.
pub(crate) const FILE: &str = "projects.json";

/// One folder and the commands run in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folder {
    /// Absolute.
    pub dir: String,
    pub used_ms: u64,
    /// Newest first.
    pub commands: Vec<RunBefore>,
}

/// The folders in `text`, newest first, bounded, without those unused
/// since `now_ms - FORGET_AFTER`. Unreadable: none.
fn parse(text: &str, now_ms: u64) -> Vec<Folder> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(list) = v.get("folders").and_then(|f| f.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<Folder> = list
        .iter()
        .filter_map(|f| {
            let dir = f.get("dir")?.as_str()?.to_string();
            let used_ms = f.get("used_ms")?.as_u64()?;
            let commands = f
                .get("commands")
                .and_then(|c| c.as_array())
                .map(|c| {
                    c.iter()
                        .filter_map(|c| {
                            Some(RunBefore {
                                command: c.get("command")?.as_str()?.to_string(),
                                names: c
                                    .get("names")
                                    .and_then(|n| n.as_array())
                                    .map(|n| {
                                        n.iter()
                                            .filter_map(|n| n.as_str())
                                            .filter(|n| earwig_core::start::is_name(n))
                                            .map(String::from)
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                            })
                        })
                        .filter(|c| !c.command.trim().is_empty())
                        .take(MAX_COMMANDS)
                        .collect()
                })
                .unwrap_or_default();
            Some(Folder {
                dir,
                used_ms,
                commands,
            })
        })
        .collect();
    tidy(&mut out, now_ms);
    out
}

/// Newest first, one entry per folder, bounded, nothing too old.
fn tidy(list: &mut Vec<Folder>, now_ms: u64) {
    let oldest = now_ms.saturating_sub(FORGET_AFTER.as_millis() as u64);
    list.retain(|f| f.used_ms >= oldest);
    list.sort_by_key(|f| std::cmp::Reverse(f.used_ms));
    let mut seen = std::collections::HashSet::new();
    list.retain(|f| seen.insert(f.dir.clone()));
    list.truncate(MAX_FOLDERS);
    for f in list.iter_mut() {
        f.commands.truncate(MAX_COMMANDS);
    }
}

fn to_json(list: &[Folder]) -> String {
    let folders: Vec<serde_json::Value> = list
        .iter()
        .map(|f| {
            serde_json::json!({
                "dir": f.dir,
                "used_ms": f.used_ms,
                "commands": f.commands.iter().map(|c| serde_json::json!({
                    "command": c.command,
                    "names": c.names,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({ "schema": 1, "folders": folders }))
        .unwrap_or_default()
}

/// `command` (names its leading assignments had) run in `dir` at
/// `now_ms`: to the front of the folder and of its commands.
fn remember(list: &mut Vec<Folder>, dir: &str, command: RunBefore, now_ms: u64) {
    let mut f = match list.iter().position(|f| f.dir == dir) {
        Some(i) => list.remove(i),
        None => Folder {
            dir: dir.to_string(),
            used_ms: now_ms,
            commands: Vec::new(),
        },
    };
    f.used_ms = now_ms;
    f.commands.retain(|c| c.command != command.command);
    f.commands.insert(0, command);
    list.insert(0, f);
    tidy(list, now_ms);
}

/// The store. See the module docs.
#[derive(Debug, Default)]
pub(crate) struct Projects {
    /// `None`: nothing is read or written (kept in memory only).
    path: Option<PathBuf>,
    list: Option<Vec<Folder>>,
    touched: Option<Instant>,
}

impl Projects {
    pub(crate) fn at(path: PathBuf) -> Projects {
        Projects {
            path: Some(path),
            ..Projects::default()
        }
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The folders, newest first (read when not held).
    pub(crate) fn folders(&mut self) -> &[Folder] {
        self.touched = Some(Instant::now());
        if self.list.is_none() {
            let now = earwig_core::now_ms();
            self.list = Some(
                self.path
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .map(|t| parse(&t, now))
                    .unwrap_or_default(),
            );
        }
        self.list.as_deref().unwrap_or_default()
    }

    /// The commands run in `dir` (absolute), newest first.
    pub(crate) fn commands(&mut self, dir: &str) -> Vec<RunBefore> {
        self.folders()
            .iter()
            .find(|f| f.dir == dir)
            .map(|f| f.commands.clone())
            .unwrap_or_default()
    }

    /// Keep `command` for `dir` and write the file. The reason when it
    /// could not be written (it is kept for this run either way).
    pub(crate) fn remember(
        &mut self,
        dir: &str,
        command: &str,
        names: &[String],
    ) -> Result<(), String> {
        let cut: String = command.chars().take(MAX_COMMAND_CHARS).collect();
        self.folders();
        let list = self.list.get_or_insert_with(Vec::new);
        remember(
            list,
            dir,
            RunBefore {
                command: cut,
                names: names.to_vec(),
            },
            earwig_core::now_ms(),
        );
        let Some(path) = &self.path else {
            return Ok(());
        };
        write(path, &to_json(list)).map_err(|e| format!("{} not saved: {e}", path.display()))
    }

    /// Let go of the list when untouched for [`UNUSED`] by `now`. True
    /// when it was let go.
    pub(crate) fn sweep(&mut self, now: Instant) -> bool {
        let stale = self.list.is_some()
            && self
                .touched
                .is_none_or(|t| now.saturating_duration_since(t) >= UNUSED);
        if stale {
            self.list = None;
        }
        stale
    }

    pub(crate) fn held(&self) -> bool {
        self.list.is_some()
    }
}

/// Write `text` to `path` whole (a temporary file, then a rename), only
/// the user may read it.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600 * 1000;

    fn rb(c: &str) -> RunBefore {
        RunBefore {
            command: c.into(),
            names: Vec::new(),
        }
    }

    #[test]
    fn commands_per_folder_are_bounded_newest_first_and_not_repeated() {
        let mut l = Vec::new();
        for i in 0..8 {
            remember(&mut l, "/p/a", rb(&format!("cmd {i}")), 1000 + i);
        }
        remember(&mut l, "/p/a", rb("cmd 5"), 2000);
        assert_eq!(l.len(), 1);
        let cmds: Vec<&str> = l[0].commands.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(cmds, ["cmd 5", "cmd 7", "cmd 6", "cmd 4", "cmd 3"]);
        assert_eq!(cmds.len(), MAX_COMMANDS);
    }

    #[test]
    fn folders_are_bounded_and_forgotten_after_ninety_days() {
        let now = 1000 * DAY;
        let mut l = Vec::new();
        for i in 0..25u64 {
            remember(
                &mut l,
                &format!("/p/{i}"),
                rb("x"),
                now - 25 * DAY + i * DAY,
            );
        }
        assert_eq!(l.len(), MAX_FOLDERS);
        assert_eq!(l[0].dir, "/p/24", "newest first");
        assert!(!l.iter().any(|f| f.dir == "/p/0"), "oldest dropped");
        // Read back 72 days later: those used more than 90 days ago (the
        // seven used 25 to 19 days before `now`) go.
        let text = to_json(&l);
        let later = parse(&text, now + 72 * DAY);
        assert!(later.iter().all(|f| f.used_ms >= now + 72 * DAY - 90 * DAY));
        assert_eq!(later.len(), 18);
        assert_eq!(later.last().map(|f| f.dir.as_str()), Some("/p/7"));
        // A file of more than the bound is cut on reading.
        let mut big = Vec::new();
        for i in 0..40u64 {
            big.push(Folder {
                dir: format!("/q/{i}"),
                used_ms: now + i,
                commands: (0..9).map(|j| rb(&format!("c{j}"))).collect(),
            });
        }
        let read = parse(&to_json(&big), now);
        assert_eq!(read.len(), MAX_FOLDERS);
        assert!(read.iter().all(|f| f.commands.len() == MAX_COMMANDS));
        assert!(parse("not json", now).is_empty());
    }

    #[test]
    fn the_file_round_trips_and_the_list_is_let_go_after_a_day() {
        let dir = std::env::temp_dir().join(format!("earwig-projects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        let mut p = Projects::at(path.clone());
        assert!(p.folders().is_empty());
        p.remember("/src/app", "uv run server.py", &["AWS_PROFILE".into()])
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let mut again = Projects::at(path.clone());
        assert_eq!(
            again.commands("/src/app"),
            [RunBefore {
                command: "uv run server.py".into(),
                names: vec!["AWS_PROFILE".into()]
            }]
        );
        assert!(again.held());
        assert!(!again.sweep(Instant::now()));
        assert!(again.sweep(Instant::now() + UNUSED));
        assert!(!again.held());
        // Read again on demand.
        assert_eq!(again.folders().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
