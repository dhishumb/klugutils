//! Starting an app again after the session died under it.
//!
//! The core restores a layout by asking the platform to launch what is
//! missing, by bundle id. X has none: an app is a window class, and a
//! class is not a command. So the command line of every process with a
//! managed window is kept on disk, and a launch runs last session's
//! commands for that class: one per process, since on X a window is
//! often a process of its own (three terminals are three commands).

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Argv = Vec<String>;

/// Last session's commands are dropped this long after the start: the
/// core has asked for what it wanted by then (its own timeout is a
/// minute), and the rest must not be started by some later restore.
const KEEP_SAVED: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(crate) struct Commands {
    path: Option<PathBuf>,
    /// Class and command of each process that has a managed window.
    live: BTreeMap<i32, (String, Argv)>,
    /// Last session's, not seen and not started again yet.
    saved: Vec<(String, Argv)>,
    loaded: Option<Instant>,
}

/// One process per line: the class, then its arguments, tab-separated.
fn parse(text: &str) -> Vec<(String, Argv)> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t').map(str::to_string);
            let class = f.next().filter(|c| !c.is_empty())?;
            let argv: Argv = f.collect();
            (!argv.is_empty()).then_some((class, argv))
        })
        .collect()
}

fn render<'a>(rows: impl Iterator<Item = &'a (String, Argv)>) -> String {
    rows.map(|(class, argv)| format!("{class}\t{}\n", argv.join("\t")))
        .collect()
}

/// The command a process was started with, as far as it can be run
/// again: a relative program name is replaced by the binary it was.
fn command_of(pid: i32) -> Option<Argv> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut argv: Argv = raw
        .split(|&b| b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    while argv.last().is_some_and(String::is_empty) {
        argv.pop();
    }
    if argv.is_empty() || argv.iter().any(|a| a.contains(['\t', '\n'])) {
        return None;
    }
    if argv[0].contains('/') && !argv[0].starts_with('/') {
        argv[0] = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()?
            .to_str()?
            .to_string();
    }
    Some(argv)
}

impl Commands {
    pub(crate) fn load(path: PathBuf, now: Instant) -> Self {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let saved = std::fs::read_to_string(&path)
            .map(|t| parse(&t))
            .unwrap_or_default();
        Self {
            path: Some(path),
            live: BTreeMap::new(),
            saved,
            loaded: Some(now),
        }
    }

    /// A window of `pid` is managed.
    pub(crate) fn note(&mut self, class: &str, pid: i32) {
        if class.is_empty() || self.live.contains_key(&pid) {
            return;
        }
        let Some(argv) = command_of(pid) else {
            return;
        };
        self.came_back(class, argv, pid);
        self.write();
    }

    fn came_back(&mut self, class: &str, argv: Argv, pid: i32) {
        if let Some(i) = self
            .saved
            .iter()
            .position(|(c, a)| c == class && *a == argv)
        {
            self.saved.remove(i);
        }
        self.live.insert(pid, (class.to_string(), argv));
    }

    /// The last window of `pid` is gone: the user closed it, and it is
    /// not something to bring back.
    pub(crate) fn gone(&mut self, pid: i32) {
        if self.live.remove(&pid).is_some() {
            self.write();
        }
    }

    /// Take last session's commands for `class`, to be run.
    fn take(&mut self, class: &str) -> Vec<Argv> {
        let (run, keep) = std::mem::take(&mut self.saved)
            .into_iter()
            .partition(|(c, _)| c == class);
        self.saved = keep;
        run.into_iter().map(|(_, argv)| argv).collect()
    }

    pub(crate) fn launch(&mut self, class: &str) -> Result<(), String> {
        let run = self.take(class);
        if run.is_empty() {
            return Err(format!("no command known for window class `{class}`"));
        }
        // The shell backgrounds the program and exits, so it belongs to
        // init and leaves no zombie with us. The program is started for
        // the person, as a key would: `LAUNCH_PID_ENV` is its pid (the
        // fresh shell's `$$`, kept by the `exec`).
        let v = tatami_protocol::LAUNCH_PID_ENV;
        let script = format!("/bin/sh -c '{v}=$$; export {v}; exec \"$@\"' sh \"$@\" &");
        for argv in run {
            Command::new("/bin/sh")
                .args(["-c", &script, "sh"])
                .args(&argv)
                .env_remove(v)
                .stdin(Stdio::null())
                .status()
                .map_err(|e| format!("cannot start /bin/sh: {e}"))?;
        }
        Ok(())
    }

    fn write(&mut self) {
        if self.loaded.is_some_and(|at| at.elapsed() > KEEP_SAVED) {
            self.saved.clear();
        }
        let Some(path) = &self.path else {
            return;
        };
        let text = render(self.live.values().chain(&self.saved));
        let tmp = path.with_extension("tmp");
        let done = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = done {
            tracing::warn!("{}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Argv {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_file_round_trips_and_skips_what_it_cannot_read() {
        let rows = vec![
            ("St".to_string(), argv(&["st", "-t", "a b", "-e", "top"])),
            (
                "Chromium".to_string(),
                argv(&["/usr/lib/chromium/chromium"]),
            ),
        ];
        assert_eq!(parse(&render(rows.iter())), rows);
        assert_eq!(parse("\tx\nlonely\n\n"), vec![]);
    }

    #[test]
    fn a_launch_runs_each_saved_process_of_the_class_once() {
        let mut c = Commands {
            saved: vec![
                ("St".into(), argv(&["st", "-e", "a"])),
                ("Chromium".into(), argv(&["chromium"])),
                ("St".into(), argv(&["st", "-e", "b"])),
            ],
            ..Commands::default()
        };
        // One of the terminals is already back (started by hand).
        c.came_back("St", argv(&["st", "-e", "a"]), 7);
        assert_eq!(c.take("St"), vec![argv(&["st", "-e", "b"])]);
        assert!(c.take("St").is_empty(), "started once");
        assert_eq!(c.saved, vec![("Chromium".into(), argv(&["chromium"]))]);
        assert!(c.launch("Nothing").is_err());
    }

    #[test]
    fn a_process_tells_its_own_command() {
        let me = command_of(std::process::id() as i32).expect("this test has a command line");
        assert!(me[0].starts_with('/') || !me[0].contains('/'));
    }
}
