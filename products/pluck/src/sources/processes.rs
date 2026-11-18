//! Running processes (decision 10): the user's own, from `ps`, sorted by
//! CPU so the hogs sit on top. Enter sends SIGTERM, ⌘⌫ SIGKILL; the panel
//! stays open and refreshes. Pluck's own daemon is listed but never
//! signalled from here.
//!
//! 3.31.3 ("plucks interface is feeling a little choppy"): `ps` runs on a
//! worker thread, never on the drawing thread. A refresh is split in two:
//! `lister` hands the thread the command (no `&mut self`), and `apply`
//! takes its result back on the UI thread.

use std::sync::Arc;

use super::{Action, Source, SourceId};
use crate::app::Row;

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub mem: f32,
}

/// What lists the processes, sorted by CPU: `ps` (`list_ps`), or a
/// test's fake. Blocking; run on a worker thread.
pub type Lister = Arc<dyn Fn() -> Result<Vec<Proc>, String> + Send + Sync>;

pub struct ProcessSource {
    procs: Vec<Proc>,
    /// This process: refused as a target (`pluck daemon stop` is the way).
    own_pid: u32,
    lister: Lister,
}

impl ProcessSource {
    pub fn new() -> ProcessSource {
        ProcessSource {
            procs: Vec::new(),
            own_pid: std::process::id(),
            lister: Arc::new(list_ps),
        }
    }

    /// The given processes, which every refresh lists again (no `ps`).
    #[cfg(test)]
    pub fn with_procs(mut procs: Vec<Proc>, own_pid: u32) -> ProcessSource {
        sort_by_cpu(&mut procs);
        let again = procs.clone();
        ProcessSource {
            procs,
            own_pid,
            lister: Arc::new(move || Ok(again.clone())),
        }
    }

    /// A refresh's lister in place of `ps` (a test's fake).
    #[cfg(test)]
    pub fn set_lister(&mut self, lister: Lister) {
        self.lister = lister;
    }

    /// The command half of a refresh, for a worker thread.
    pub fn lister(&self) -> Lister {
        self.lister.clone()
    }

    /// Take a refresh's result. On failure the list is emptied and the
    /// reason logged.
    pub fn apply(&mut self, listed: Result<Vec<Proc>, String>) {
        match listed {
            Ok(procs) => self.procs = procs,
            Err(e) => {
                say!("processes: {e}");
                self.procs.clear();
            }
        }
    }

    fn name_of(&self, pid: u32) -> Option<&str> {
        self.procs
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.name.as_str())
    }

    /// Send SIGTERM (SIGKILL with `force`) to `pid`; returns the line the
    /// footer shows (`sent TERM to 1234 Safari`, or why not).
    pub fn signal(&self, pid: u32, force: bool) -> String {
        let sig = if force { "KILL" } else { "TERM" };
        let who = match self.name_of(pid) {
            Some(n) => format!("{pid} {n}"),
            None => pid.to_string(),
        };
        if let Some(why) = refusal(pid, self.own_pid) {
            return why;
        }
        let out = std::process::Command::new("/bin/kill")
            .arg(format!("-{sig}"))
            .arg(pid.to_string())
            .output();
        let msg = match out {
            Ok(o) if o.status.success() => format!("sent {sig} to {who}"),
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                // "kill: 1234: Operation not permitted" → the reason.
                let reason = err.trim().rsplit(": ").next().unwrap_or("failed").trim();
                format!(
                    "{sig} to {who} failed: {}",
                    if reason.is_empty() { "failed" } else { reason }
                )
            }
            Err(e) => format!("{sig} to {who} failed: {e}"),
        };
        say!("processes: {msg}");
        msg
    }
}

/// Why a signal to `pid` is refused, if it is: Pluck's own daemon.
pub fn refusal(pid: u32, own_pid: u32) -> Option<String> {
    (pid == own_pid).then(|| {
        format!(
            "that is the {} daemon; use `{} daemon stop`",
            crate::brand::APP_NAME,
            crate::brand::CLI
        )
    })
}

fn sort_by_cpu(procs: &mut [Proc]) {
    procs.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
}

/// This user's processes from `ps`, sorted by CPU. Blocking (about 30 ms).
fn list_ps() -> Result<Vec<Proc>, String> {
    let mut procs = parse_ps(&run_ps()?);
    sort_by_cpu(&mut procs);
    Ok(procs)
}

/// `ps` for this user's processes: pid, %cpu, %mem, executable path.
/// (`-x -U <uid>`, not `-ax`: with `-a`, macOS `ps` lists every user's
/// processes whatever `-U` says, and killing those needs root.)
fn run_ps() -> Result<String, String> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-x", "-U", &uid(), "-o", "pid=,pcpu=,pmem=,comm="])
        .output()
        .map_err(|e| format!("ps: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ps failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn uid() -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }.to_string()
}

#[cfg(not(target_os = "macos"))]
fn uid() -> String {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// The first whitespace-separated word of `s`, and the rest with its
/// leading whitespace removed.
fn word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let end = s.find(char::is_whitespace)?;
    Some((&s[..end], s[end..].trim_start()))
}

/// Parse `ps -o pid=,pcpu=,pmem=,comm=` lines: three numbers, then the
/// executable path, which may contain spaces. Unparsable lines are
/// skipped.
pub fn parse_ps(text: &str) -> Vec<Proc> {
    text.lines()
        .filter_map(|line| {
            let (pid, rest) = word(line)?;
            let (cpu, rest) = word(rest)?;
            let (mem, path) = word(rest)?;
            let path = path.trim_end();
            if path.is_empty() {
                return None;
            }
            Some(Proc {
                pid: pid.parse().ok()?,
                cpu: cpu.parse().ok()?,
                mem: mem.parse().ok()?,
                name: display_name(path),
            })
        })
        .collect()
}

/// An app bundle's executable (`…/Safari.app/Contents/MacOS/Safari`)
/// shows as the app (`Safari`); anything else as its basename.
pub fn display_name(path: &str) -> String {
    const EXE: &str = ".app/Contents/MacOS/";
    if let Some(i) = path.rfind(EXE) {
        let bundle = &path[..i];
        let app = bundle.rsplit('/').next().unwrap_or(bundle);
        if !app.is_empty() {
            return app.to_string();
        }
    }
    path.rsplit('/').next().unwrap_or(path).to_string()
}

impl Source for ProcessSource {
    fn id(&self) -> SourceId {
        SourceId::Processes
    }

    fn name(&self) -> &str {
        "Processes"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Name or pid, case-insensitive substring.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        self.procs
            .iter()
            .filter(|p| super::matches(&p.name, &q) || p.pid.to_string().contains(&q))
            .map(|p| Row::Line {
                source: SourceId::Processes,
                text: p.name.clone(),
                hint: format!("{}   {:.1}% cpu   {:.1}% mem", p.pid, p.cpu, p.mem),
                id: p.pid as u64,
            })
            .collect()
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Line {
                source: SourceId::Processes,
                id,
                ..
            } => Action::Signal {
                pid: *id as u32,
                force: false,
            },
            _ => Action::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = "\
    1   0.0  0.1 /usr/libexec/logd
   42   1.5  0.3 /bin/zsh
  731  12.0  2.4 /Applications/Safari.app/Contents/MacOS/Safari
 4300   0.2  0.1 /Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)
 5150   3.0  0.0 /Users/me/My Tools/run job
 9999   0.0  0.0 /System/Library/CoreServices/Software Update.app/Contents/Resources/suhelperd
garbage line
";

    fn by_pid(procs: &[Proc], pid: u32) -> &Proc {
        procs.iter().find(|p| p.pid == pid).unwrap()
    }

    #[test]
    fn ps_lines_parse_with_spaces_and_app_bundles() {
        let procs = parse_ps(FIXTURE);
        assert_eq!(procs.len(), 6, "{procs:?}");
        let zsh = by_pid(&procs, 42);
        assert_eq!((zsh.name.as_str(), zsh.cpu, zsh.mem), ("zsh", 1.5, 0.3));
        let safari = by_pid(&procs, 731);
        assert_eq!(
            (safari.name.as_str(), safari.cpu, safari.mem),
            ("Safari", 12.0, 2.4)
        );
        assert_eq!(by_pid(&procs, 4300).name, "Code Helper (Plugin)");
        assert_eq!(by_pid(&procs, 5150).name, "run job", "path with spaces");
        assert_eq!(
            by_pid(&procs, 9999).name,
            "suhelperd",
            "a bundle's helper is not the app"
        );
    }

    #[test]
    fn rows_sort_by_cpu_and_match_name_or_pid() {
        let src = ProcessSource::with_procs(parse_ps(FIXTURE), 999_999);
        let pids = |rows: Vec<Row>| {
            rows.iter()
                .map(|r| match r {
                    Row::Line { id, .. } => *id,
                    _ => panic!("process rows are lines"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(pids(src.rows(0, "")), [731, 5150, 42, 4300, 1, 9999]);
        assert_eq!(pids(src.rows(0, "42")), [42], "pid 42 and nothing else");
        assert_eq!(pids(src.rows(0, "SAF")), [731]);
        let row = &src.rows(0, "zsh")[0];
        assert_eq!(
            src.activate(row),
            Action::Signal {
                pid: 42,
                force: false
            }
        );
        let Row::Line { hint, .. } = row else {
            unreachable!()
        };
        assert_eq!(hint, "42   1.5% cpu   0.3% mem");
    }

    #[test]
    fn the_daemon_itself_is_refused() {
        assert!(refusal(42, 42).unwrap().contains("daemon stop"));
        assert_eq!(refusal(41, 42), None);
        // A fixture whose "own" pid does not exist: even if the refusal
        // were skipped, `kill` would only fail with "No such process".
        let src = ProcessSource::with_procs(Vec::new(), 999_999);
        assert!(src.signal(999_999, true).contains("daemon stop"));
    }
}
