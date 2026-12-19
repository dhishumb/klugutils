//! `kludge debug --project` (8.19, `docs/plans/kludge-debug-one-tab.md`):
//! Kludge starts `issei launch ... --events <file>` itself, with no pane,
//! and reads the events file. This module is the launcher's half - the
//! command line, the child, the events tail and the stop - with no UI:
//! `debug_project.rs` turns what it reads into the editor's state.
//!
//! **The child.** Issei by its full path (the client resolved it, or the
//! session's child env `PATH`), the session's child env, stdin and stdout
//! `/dev/null` (Issei writes each event as text on stdout too; nobody
//! reads it, and a pipe nobody drains would fill), stderr piped to a
//! reader thread (its lines go to the Issei tab), its own process group.
//!
//! **The events file** is made here, `create_new` and mode 0600, in
//! `<kludge run dir>/debug/` (0700), named `issei-events-<kludge
//! pid>-<n>.jsonl`, before Issei starts (Issei truncates it, which keeps
//! the mode). The tail thread owns the child: it reads each line into a
//! shared [`LaunchLog`], reaps Issei when it exits, reads what is left and
//! removes the file. Files of a kludge that is gone are swept at the next
//! start. Kludge logs nothing from the events (Design 9).
//!
//! **The stop** is exactly one SIGTERM to Issei ([`IsseiLaunch::stop`],
//! also on drop): Issei stops every app, restores the `.env` files and
//! writes `down`. The signal is sent under the log's lock, which is also
//! where the tail thread records the reap, so a reaped pid is never
//! signalled.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The oldest Issei Kludge drives: 5.0.0 ends every refusal after the
/// events file opened with a `fail` and a `down` (`--events` and
/// `--debug-apps` are 3.0.0's).
pub const ISSEI_MIN: (u32, u32, u32) = (5, 0, 0);

/// Program output and Issei lines kept for a session (and a later
/// adoption of a detached launch); the oldest go first.
pub(crate) const LINES_KEPT: usize = 10_000;

/// How often the tail looks again at the end of the file.
const TAIL_EVERY: Duration = Duration::from_millis(40);

/// What `kludge debug --project` / `--profile` hands the editor (the JSON
/// after [`kludge_tab_api::TARGET_DEBUG_PROJECT`]). No project and no
/// profile: the picker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugProjectOpen {
    /// A project's slug (`issei launch <slug>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// A run profile (`issei launch --profile <name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// `--env <e>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// `--apps a,b`: which apps launch (a project only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// `--debug-apps a,b`: these under the debugger, the rest run; none:
    /// `--mode debug` (every app).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub debug_apps: Vec<String>,
    /// `--env-policy <p>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_policy: Option<String>,
    /// Issei's absolute path as the client found it; `None`: looked up on
    /// the session's child env `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issei: Option<String>,
    /// The invoking client's environment for Issei (8.19.1): the values of
    /// [`CLIENT_ENV_KEYS`] where `kludge debug --project` ran. A server
    /// starts Issei with its own environment; these replace it, so Issei
    /// sees what the pane had (the profile's `[env]` part still goes on
    /// top, as it would over a standalone Kludge's). Empty (the picker, an
    /// older client): the server's environment as it is.
    #[serde(default, skip_serializing_if = "ClientEnv::is_empty")]
    pub client_env: ClientEnv,
}

/// The variables `kludge debug --project` carries from its own
/// environment to Issei (8.19.1). `PATH`: the programs Issei and the apps
/// find (uv, python, node). `UV_PROJECT_ENVIRONMENT`: the venv Issei's
/// `uv run` and its venv lookup use (Pluck sets it per launch).
/// `ISSEI_HOME` / `KLUG_HOME`: which Issei store Issei opens (a pane on a
/// scratch home must launch from that store, as its own `issei` calls do).
pub const CLIENT_ENV_KEYS: [&str; 4] =
    ["PATH", "UV_PROJECT_ENVIRONMENT", "ISSEI_HOME", "KLUG_HOME"];

/// [`DebugProjectOpen::client_env`]: each key with its value, `None` when
/// it was unset in the client (then removed for Issei). Its `Debug` names
/// the keys only: a value is never logged.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClientEnv(pub Vec<(String, Option<String>)>);

impl ClientEnv {
    /// This process's values of [`CLIENT_ENV_KEYS`]; a value that is not
    /// UTF-8 is left out (the server's then stays).
    pub fn capture() -> Self {
        Self::from_lookup(|k| std::env::var_os(k))
    }

    /// [`ClientEnv::capture`] over `get` (tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Self {
        Self(
            CLIENT_ENV_KEYS
                .iter()
                .filter_map(|k| match get(k) {
                    None => Some((k.to_string(), None)),
                    Some(v) => v.into_string().ok().map(|v| (k.to_string(), Some(v))),
                })
                .collect(),
        )
    }

    /// Nothing carried.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Set (or remove) each carried variable on `cmd`; anything but
    /// [`CLIENT_ENV_KEYS`] is ignored.
    pub(crate) fn apply(&self, cmd: &mut Command) {
        for (k, v) in &self.0 {
            if !CLIENT_ENV_KEYS.contains(&k.as_str()) {
                continue;
            }
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
    }
}

impl std::fmt::Debug for ClientEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<String> = self
            .0
            .iter()
            .map(|(k, v)| {
                if v.is_some() {
                    k.clone()
                } else {
                    format!("-{k}")
                }
            })
            .collect();
        write!(f, "ClientEnv({})", keys.join(" "))
    }
}

impl DebugProjectOpen {
    /// No project and no profile: the editor shows the picker.
    pub fn is_picker(&self) -> bool {
        self.project.is_none() && self.profile.is_none()
    }

    /// The project or profile, as the header names it.
    pub fn name(&self) -> String {
        self.profile
            .clone()
            .or_else(|| self.project.clone())
            .unwrap_or_default()
    }

    /// What a detached launch is kept under (and found by again): the
    /// kind, the name and the env.
    pub fn key(&self) -> String {
        let (kind, name) = match (&self.profile, &self.project) {
            (Some(p), _) => ("profile", p.as_str()),
            (None, Some(s)) => ("project", s.as_str()),
            (None, None) => ("none", ""),
        };
        format!("{kind}:{name}@{}", self.env.as_deref().unwrap_or(""))
    }

    /// `issei launch ...` with the events file at `events` (argv after
    /// the program). Never a value of the project's env: names only.
    pub fn launch_args(&self, events: &Path) -> Vec<String> {
        let mut a: Vec<String> = vec!["launch".into()];
        if let Some(p) = &self.profile {
            a.extend(["--profile".into(), p.clone()]);
        } else if let Some(s) = &self.project {
            a.push(s.clone());
        }
        if let Some(e) = &self.env {
            a.extend(["--env".into(), e.clone()]);
        }
        if !self.apps.is_empty() {
            a.extend(["--apps".into(), self.apps.join(",")]);
        }
        if self.debug_apps.is_empty() {
            a.extend(["--mode".into(), "debug".into()]);
        } else {
            a.extend(["--debug-apps".into(), self.debug_apps.join(",")]);
        }
        if let Some(p) = &self.env_policy {
            a.extend(["--env-policy".into(), p.clone()]);
        }
        a.extend([
            "--force".into(),
            "--events".into(),
            events.display().to_string(),
        ]);
        a
    }
}

/// `issei 7.3.0` (clap's `--version`) -> `(7, 3, 0)`.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text.split_whitespace().last()?;
    let word = word.trim_start_matches('v');
    let mut it = word.split(['.', '-', '+']);
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    let patch = it.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

/// `name` on `env`'s `PATH` (the last `PATH` there), else this process's;
/// the first executable file wins. `None`: not found.
pub fn find_program(name: &str, env: &[(String, String)]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| std::ffi::OsString::from(v))
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// One planned app (`planned`'s `apps[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedApp {
    /// Issei's id: `app`, or `slug/app` in a launch that spans projects.
    pub(crate) id: String,
    /// Started under its debugger (`mode` is `debug`).
    pub(crate) debug: bool,
    /// `debugpy` / `node` / `lldb` / `none`, when Issei named one.
    pub(crate) adapter: Option<String>,
    pub(crate) debug_port: Option<u16>,
}

/// `debug_ready`: the app's debugger listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ready {
    pub(crate) app: String,
    pub(crate) adapter: String,
    /// `None` for lldb (it is ready at spawn).
    pub(crate) port: Option<u16>,
    /// The app's folder (the debug set's root for it).
    pub(crate) cwd: String,
    pub(crate) root: String,
    /// Issei 6.0.0: the file the program starts in.
    pub(crate) entry: Option<String>,
    /// Issei 7.4.0: the app imports a native (pyo3 / maturin) extension.
    pub(crate) native: Option<crate::debug_set::NativeArg>,
}

/// One event of the file, as the editor uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ev {
    Planned(Vec<PlannedApp>),
    /// A line the app printed, as printed (control characters other than
    /// tab and SGR dropped).
    Output {
        app: String,
        stderr: bool,
        line: String,
    },
    Spawned {
        app: String,
        pid: Option<u32>,
    },
    Up(String),
    Done(String),
    Exited {
        app: String,
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// `app` is a planned app's id, or the launch's label (a refusal).
    Fail {
        app: String,
        reason: String,
    },
    DebugReady(Ready),
    DebugFail {
        app: String,
        reason: String,
    },
    AllUp,
    Stopping(String),
    /// Issei is taking every app down (a stop, or a service that failed:
    /// the culprits). The apps' exits that follow are not news.
    Teardown {
        reason: String,
        culprits: Vec<String>,
    },
    Down {
        errors: Vec<String>,
    },
    /// A line for the Issei tab only (pre-flight, env written, pre-steps,
    /// `launch.json`, teardown, Issei's own stderr).
    Note {
        text: String,
        error: bool,
    },
}

impl Ev {
    /// The Issei tab's line for it, if any, and whether it is an error.
    pub(crate) fn issei_line(&self) -> Option<(String, bool)> {
        Some(match self {
            Ev::Planned(apps) => (
                format!(
                    "planned: {}",
                    apps.iter()
                        .map(|a| if a.debug {
                            format!("{} (debug)", a.id)
                        } else {
                            a.id.clone()
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                false,
            ),
            Ev::Output { .. } => return None,
            Ev::Spawned { app, pid } => (
                match pid {
                    Some(p) => format!("{app}: started (pid {p})"),
                    None => format!("{app}: started"),
                },
                false,
            ),
            Ev::Up(app) => (format!("{app}: up"), false),
            Ev::Done(app) => (format!("{app}: done"), false),
            Ev::Exited { app, code, signal } => (
                format!("{app}: exited ({})", exit_words(*code, *signal)),
                code.is_none_or(|c| c != 0),
            ),
            Ev::Fail { app, reason } if app.is_empty() => (format!("failed: {reason}"), true),
            Ev::Fail { app, reason } => (format!("{app}: failed: {reason}"), true),
            Ev::DebugReady(r) => (
                match r.port {
                    Some(p) => format!(
                        "{}: debugger ({}) listening on 127.0.0.1:{p}",
                        r.app, r.adapter
                    ),
                    None => format!("{}: debugger ({}) ready", r.app, r.adapter),
                },
                false,
            ),
            Ev::DebugFail { app, reason } => {
                (format!("{app}: the debugger did not start: {reason}"), true)
            }
            Ev::AllUp => ("all apps up".into(), false),
            Ev::Stopping(sig) => (format!("stopping ({sig})"), false),
            Ev::Teardown { reason, culprits } if culprits.is_empty() => {
                (format!("teardown: {reason}"), false)
            }
            Ev::Teardown { reason, culprits } => (
                format!("teardown: {reason} ({})", culprits.join(", ")),
                true,
            ),
            Ev::Down { errors } if errors.is_empty() => ("down".into(), false),
            Ev::Down { errors } => (format!("down: {}", errors.join("; ")), true),
            Ev::Note { text, error } => (text.clone(), *error),
        })
    }
}

/// `code 1` / `signal 15` / `code ?`.
pub(crate) fn exit_words(code: Option<i32>, signal: Option<i32>) -> String {
    match (code, signal) {
        (Some(c), _) => format!("code {c}"),
        (None, Some(s)) => format!("signal {s}"),
        (None, None) => "code ?".into(),
    }
}

/// `s` with what a cell must never hold taken out: control characters
/// but tab and ESC (an SGR sequence is painted, then dropped, by the
/// console row), and a carriage return.
pub(crate) fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\t' || c == '\u{1b}' || !c.is_control())
        .collect()
}

fn text_of(v: &serde_json::Value, key: &str) -> String {
    match &v[key] {
        serde_json::Value::String(s) => clean_text(s),
        serde_json::Value::Null => String::new(),
        other => clean_text(&other.to_string()),
    }
}

fn opt_text(v: &serde_json::Value, key: &str) -> Option<String> {
    v[key]
        .as_str()
        .map(clean_text)
        .filter(|s| !s.trim().is_empty())
}

fn port_of(v: &serde_json::Value) -> Option<u16> {
    v.as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
}

/// One line of the events file (Issei's `cli_out::run_event_json`, and
/// the CLI's own `stopping` / `preflight`), or `None` for what Kludge does
/// not use (an event type it does not know is skipped: Issei may add
/// some).
pub(crate) fn parse_event(line: &str) -> Option<Ev> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let app = text_of(&v, "app");
    Some(match v["type"].as_str()? {
        "planned" => Ev::Planned(
            v["apps"]
                .as_array()?
                .iter()
                .map(|a| PlannedApp {
                    id: text_of(a, "app"),
                    debug: a["mode"]
                        .as_str()
                        .is_some_and(|m| m.eq_ignore_ascii_case("debug")),
                    adapter: opt_text(a, "adapter").map(|s| s.to_ascii_lowercase()),
                    debug_port: port_of(&a["debug_port"]),
                })
                .filter(|a| !a.id.is_empty())
                .collect(),
        ),
        "output" => Ev::Output {
            app,
            stderr: v["stream"] == "stderr",
            line: text_of(&v, "line"),
        },
        "spawned" => Ev::Spawned {
            app,
            pid: v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()),
        },
        "up" => Ev::Up(app),
        "done" => Ev::Done(app),
        "exited" => Ev::Exited {
            app,
            code: v["code"].as_i64().and_then(|c| i32::try_from(c).ok()),
            signal: v["signal"].as_i64().and_then(|c| i32::try_from(c).ok()),
        },
        "fail" => Ev::Fail {
            app,
            reason: text_of(&v, "reason"),
        },
        "debug_ready" => Ev::DebugReady(Ready {
            app,
            adapter: text_of(&v, "adapter").to_ascii_lowercase(),
            port: port_of(&v["port"]),
            cwd: text_of(&v, "cwd"),
            root: text_of(&v, "root"),
            entry: opt_text(&v, "entry"),
            native: crate::debug_native::native_arg_of(&v),
        }),
        "debug_fail" => Ev::DebugFail {
            app,
            reason: text_of(&v, "reason"),
        },
        "all_up" => Ev::AllUp,
        "stopping" => Ev::Stopping(text_of(&v, "signal")),
        "down" => Ev::Down {
            errors: v["errors"]
                .as_array()
                .map(|e| {
                    e.iter()
                        .map(|x| x.as_str().map(clean_text).unwrap_or_else(|| x.to_string()))
                        .collect()
                })
                .unwrap_or_default(),
        },
        "preflight" => {
            let level = text_of(&v, "level");
            let text = text_of(&v, "text");
            let error = level.eq_ignore_ascii_case("error");
            let text = if app.is_empty() {
                format!("{level}: {text}")
            } else {
                format!("{level}: {app}: {text}")
            };
            Ev::Note { text, error }
        }
        "env" => Ev::Note {
            text: format!("{app}: env written ({})", text_of(&v, "policy")),
            error: false,
        },
        "pre" => match (v["phase"].as_str(), v["ok"].as_bool()) {
            (Some("start"), _) => Ev::Note {
                text: format!("{app}: pre-step started"),
                error: false,
            },
            (_, Some(false)) => Ev::Note {
                text: format!("{app}: pre-step failed"),
                error: true,
            },
            _ => Ev::Note {
                text: format!("{app}: pre-step done"),
                error: false,
            },
        },
        "launch_json" => Ev::Note {
            text: format!("launch.json attach entries: {}", text_of(&v, "path")),
            error: false,
        },
        "teardown" => Ev::Teardown {
            reason: text_of(&v, "reason"),
            culprits: v["culprits"]
                .as_array()
                .map(|c| {
                    c.iter()
                        .filter_map(|x| x.as_str().map(clean_text))
                        .collect()
                })
                .unwrap_or_default(),
        },
        _ => return None,
    })
}

/// What the tail has read, shared with the editor (which copies what is
/// new in `poll`). State events are kept whole (a few per app); output
/// and notes in a ring of [`LINES_KEPT`]. One sequence over both, so the
/// editor sees them in file order.
#[derive(Debug, Default)]
pub(crate) struct LaunchLog {
    seq: u64,
    events: Vec<(u64, Ev)>,
    lines: VecDeque<(u64, Ev)>,
    /// Issei exited (and was reaped): how.
    pub(crate) exited: Option<String>,
    /// SIGTERMs sent (one at most).
    pub(crate) terms: u32,
    /// Issei's pid (its group's too).
    pid: i32,
}

impl LaunchLog {
    pub(crate) fn push(&mut self, ev: Ev) {
        self.seq += 1;
        let seq = self.seq;
        match ev {
            Ev::Output { .. } | Ev::Note { .. } => {
                self.lines.push_back((seq, ev));
                while self.lines.len() > LINES_KEPT {
                    self.lines.pop_front();
                }
            }
            ev => self.events.push((seq, ev)),
        }
    }

    /// Everything after `seen`, in order, and the newest sequence.
    pub(crate) fn since(&self, seen: u64) -> (Vec<Ev>, u64) {
        if self.seq <= seen {
            return (Vec::new(), seen);
        }
        let ev_from = self.events.partition_point(|(s, _)| *s <= seen);
        let (front, back) = self.lines.as_slices();
        let mut lines: Vec<&(u64, Ev)> = Vec::new();
        for part in [front, back] {
            let from = part.partition_point(|(s, _)| *s <= seen);
            lines.extend(&part[from..]);
        }
        let mut out: Vec<&(u64, Ev)> = self.events[ev_from..].iter().chain(lines).collect();
        out.sort_by_key(|(s, _)| *s);
        (out.into_iter().map(|(_, e)| e.clone()).collect(), self.seq)
    }

    /// Whether `down` was read.
    pub(crate) fn down(&self) -> bool {
        self.events
            .iter()
            .any(|(_, e)| matches!(e, Ev::Down { .. }))
    }
}

fn lock(log: &Mutex<LaunchLog>) -> MutexGuard<'_, LaunchLog> {
    log.lock().unwrap_or_else(|e| e.into_inner())
}

/// The run dir's `debug/` folder (0700), made when missing.
pub(crate) fn events_dir(base: Option<&Path>) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let base = match base {
        Some(b) => b.to_path_buf(),
        None => klug_paths::run_dir(klug_paths::Product::Kludge)
            .ok_or("no run directory for kludge (HOME unset?)")?,
    };
    let dir = base.join("debug");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// Remove the events files of kludge processes that are gone (a crash
/// left them; each holds a launch's output).
pub(crate) fn sweep_stale(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name
            .strip_prefix("issei-events-")
            .and_then(|r| r.split('-').next())
            .and_then(|p| p.parse::<i32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() as i32 && !alive(pid) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 checks the pid and sends nothing.
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

static NEXT_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A running `issei launch` (or one that has ended and is being reaped).
pub(crate) struct IsseiLaunch {
    pub(crate) log: Arc<Mutex<LaunchLog>>,
    /// The events file (removed once Issei has exited; the tests check it).
    #[cfg(test)]
    pub(crate) events: PathBuf,
}

impl IsseiLaunch {
    /// Start `program` with `open`'s launch in `cwd` under `env`, its
    /// events file in `dir`. An error is one line for the status bar.
    pub(crate) fn start(
        program: &Path,
        open: &DebugProjectOpen,
        dir: &Path,
        cwd: &Path,
        env: &[(String, String)],
    ) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::process::CommandExt;
        sweep_stale(dir);
        let n = NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let events = dir.join(format!("issei-events-{}-{n}.jsonl", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&events)
            .map_err(|e| format!("events file {}: {e}", events.display()))?;
        let mut cmd = Command::new(program);
        cmd.args(open.launch_args(&events))
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        // The client's environment first (what a standalone Kludge in
        // that pane would have had), the session's profile over it.
        open.client_env.apply(&mut cmd);
        kludge_tab_api::apply_env(&mut cmd, env);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&events);
                return Err(format!("{}: {e}", program.display()));
            }
        };
        let log = Arc::new(Mutex::new(LaunchLog {
            pid: child.id() as i32,
            ..LaunchLog::default()
        }));
        if let Some(err) = child.stderr.take() {
            let log = log.clone();
            let _ = std::thread::Builder::new()
                .name("kludge-issei-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(err).lines() {
                        let Ok(line) = line else { break };
                        let text = clean_text(&line);
                        if !text.trim().is_empty() {
                            lock(&log).push(Ev::Note {
                                text: format!("issei: {text}"),
                                error: false,
                            });
                        }
                    }
                });
        }
        {
            let (log, path) = (log.clone(), events.clone());
            std::thread::Builder::new()
                .name("kludge-issei-events".into())
                .spawn(move || tail(file, &path, &log, child))
                .map_err(|e| format!("events reader: {e}"))?;
        }
        Ok(Self {
            log,
            #[cfg(test)]
            events,
        })
    }

    /// Ask Issei to stop the apps: one SIGTERM, never a second, never
    /// after it wrote `down` or was reaped. True when one went now.
    pub(crate) fn stop(&self) -> bool {
        stop_log(&self.log)
    }

    /// A handle on this launch for the server (`DebugSetBoard`): it can
    /// stop it and see it end from any thread, whoever holds the launch.
    pub(crate) fn handle(&self) -> LaunchHandle {
        LaunchHandle(self.log.clone())
    }
}

/// The one SIGTERM ([`IsseiLaunch::stop`]).
fn stop_log(log: &Mutex<LaunchLog>) -> bool {
    let mut g = lock(log);
    if g.terms > 0 || g.exited.is_some() || g.down() || g.pid <= 0 {
        return false;
    }
    g.terms += 1;
    // SAFETY: a pid this process spawned and has not reaped (the reap is
    // recorded under this lock).
    unsafe { libc::kill(g.pid, libc::SIGTERM) == 0 }
}

/// A running launch as the server sees it (8.19.1): `kludge debug
/// --project <slug> --stop`, the server's own stop and the session's end
/// reach it through this, from the moment Issei starts - whether a
/// session shows it, a detach left it on the board, or no debugger ever
/// attached.
#[derive(Clone)]
pub struct LaunchHandle(Arc<Mutex<LaunchLog>>);

impl LaunchHandle {
    /// [`IsseiLaunch::stop`]: one SIGTERM, never a second.
    pub fn stop(&self) -> bool {
        stop_log(&self.0)
    }

    /// Issei wrote `down`: every app stopped, the `.env` files restored.
    pub fn is_down(&self) -> bool {
        lock(&self.0).down()
    }

    /// Issei exited (and was reaped): how (`exit 0`, `signal 9`).
    pub fn exited(&self) -> Option<String> {
        lock(&self.0).exited.clone()
    }

    /// Neither `down` nor exited: its apps may be running.
    pub fn is_live(&self) -> bool {
        let g = lock(&self.0);
        g.exited.is_none() && !g.down()
    }

    /// SIGTERMs sent so far (tests: never more than one).
    pub fn terms(&self) -> u32 {
        lock(&self.0).terms
    }
}

impl std::fmt::Debug for LaunchHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let g = lock(&self.0);
        write!(f, "LaunchHandle(pid {}, down {})", g.pid, g.down())
    }
}

/// Wait until every one of `launches` wrote `down` or exited, at most
/// `wait`. True when all did.
pub fn wait_down(launches: &[LaunchHandle], wait: Duration) -> bool {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if launches.iter().all(|l| !l.is_live()) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

impl Drop for IsseiLaunch {
    /// The session or the tab ended: the apps stop (the tail thread reaps
    /// Issei and removes the file).
    fn drop(&mut self) {
        self.stop();
    }
}

/// The tail thread: each complete line of `file` parsed into `log`; at
/// the end of the file, Issei reaped when it exited, the rest read, the
/// file removed.
fn tail(file: std::fs::File, path: &Path, log: &Mutex<LaunchLog>, mut child: Child) {
    let mut reader = BufReader::new(file);
    let mut partial = String::new();
    let mut last_pass = false;
    loop {
        let mut chunk = String::new();
        match reader.read_line(&mut chunk) {
            Ok(0) => {
                if last_pass {
                    break;
                }
                {
                    let mut g = lock(log);
                    if let Ok(Some(st)) = child.try_wait() {
                        use std::os::unix::process::ExitStatusExt;
                        g.exited = Some(match (st.code(), st.signal()) {
                            (Some(c), _) => format!("exit {c}"),
                            (None, Some(s)) => format!("signal {s}"),
                            _ => "ended".into(),
                        });
                        last_pass = true;
                        continue;
                    }
                }
                std::thread::sleep(TAIL_EVERY);
            }
            Ok(_) => {
                partial.push_str(&chunk);
                if partial.ends_with('\n') {
                    if let Some(ev) = parse_event(&partial) {
                        lock(log).push(ev);
                    }
                    partial.clear();
                }
            }
            Err(_) => {
                // Not UTF-8: skip the bytes up to the next newline.
                let mut skip = Vec::new();
                let _ = reader.by_ref().take(1 << 20).read_until(b'\n', &mut skip);
                partial.clear();
            }
        }
    }
    if !partial.trim().is_empty()
        && let Some(ev) = parse_event(&partial)
    {
        lock(log).push(ev);
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8.19.1: the client's variables are the allowlist only, an unset
    /// one is carried as a removal, they survive the JSON, and neither the
    /// open's `Debug` nor the env's shows a value.
    #[test]
    fn the_client_env_is_the_allowlist_and_its_debug_names_keys_only() {
        let env = ClientEnv::from_lookup(|k| match k {
            "PATH" => Some("/secret/bin:/usr/bin".into()),
            "UV_PROJECT_ENVIRONMENT" => Some("/venvs/v".into()),
            "HOME" => Some("/Users/x".into()),
            _ => None,
        });
        assert_eq!(
            env.0,
            [
                ("PATH".to_string(), Some("/secret/bin:/usr/bin".to_string())),
                ("UV_PROJECT_ENVIRONMENT".into(), Some("/venvs/v".into())),
                ("ISSEI_HOME".into(), None),
                ("KLUG_HOME".into(), None),
            ]
        );
        let open = DebugProjectOpen {
            project: Some("acme".into()),
            client_env: env.clone(),
            ..Default::default()
        };
        let back: DebugProjectOpen =
            serde_json::from_str(&serde_json::to_string(&open).unwrap()).unwrap();
        assert_eq!(back, open);
        let shown = format!("{open:?}");
        assert!(
            shown.contains("ClientEnv(PATH UV_PROJECT_ENVIRONMENT -ISSEI_HOME -KLUG_HOME)"),
            "{shown}"
        );
        assert!(
            !shown.contains("/secret/bin") && !shown.contains("/venvs/v"),
            "{shown}"
        );
        // An older client's JSON (no field): nothing carried.
        let old: DebugProjectOpen = serde_json::from_str(r#"{"project":"acme"}"#).unwrap();
        assert!(old.client_env.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("client_env"));

        // Applied: set, removed, and a key off the list ignored.
        let mut cmd = Command::new("/bin/true");
        ClientEnv(vec![
            ("UV_PROJECT_ENVIRONMENT".into(), Some("/venvs/v".into())),
            ("ISSEI_HOME".into(), None),
            ("LD_PRELOAD".into(), Some("/evil.so".into())),
        ])
        .apply(&mut cmd);
        let set: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            set,
            [
                ("ISSEI_HOME".to_string(), None),
                ("UV_PROJECT_ENVIRONMENT".into(), Some("/venvs/v".into())),
            ]
        );
    }

    #[test]
    fn the_launch_line_mirrors_issei() {
        let ev = Path::new("/run/k/debug/e.jsonl");
        let open = DebugProjectOpen {
            project: Some("acme".into()),
            env: Some("dit".into()),
            apps: vec!["api".into(), "web".into()],
            ..Default::default()
        };
        assert_eq!(
            open.launch_args(ev),
            [
                "launch",
                "acme",
                "--env",
                "dit",
                "--apps",
                "api,web",
                "--mode",
                "debug",
                "--force",
                "--events",
                "/run/k/debug/e.jsonl"
            ]
        );
        let open = DebugProjectOpen {
            profile: Some("both".into()),
            debug_apps: vec!["api".into()],
            env_policy: Some("issei-wins".into()),
            ..Default::default()
        };
        assert_eq!(
            open.launch_args(ev),
            [
                "launch",
                "--profile",
                "both",
                "--debug-apps",
                "api",
                "--env-policy",
                "issei-wins",
                "--force",
                "--events",
                "/run/k/debug/e.jsonl"
            ]
        );
        assert_eq!(open.key(), "profile:both@");
        assert!(DebugProjectOpen::default().is_picker());
    }

    #[test]
    fn versions_parse() {
        assert_eq!(parse_version("issei 7.3.0\n"), Some((7, 3, 0)));
        assert_eq!(parse_version("issei 5.0"), Some((5, 0, 0)));
        assert_eq!(parse_version("issei v6.1.2-rc1"), Some((6, 1, 2)));
        assert_eq!(parse_version("nope"), None);
        assert!(parse_version("issei 4.9.9").unwrap() < ISSEI_MIN);
    }

    /// Every event shape Issei writes (`cli_out::run_event_json`, the
    /// CLI's `stopping` and `preflight`), as Kludge reads it.
    #[test]
    fn every_event_shape_parses() {
        let planned = r#"{"type":"planned","apps":[{"app":"api","kind":"python","role":"service","port":8000,"debug_port":5678,"argv":["x"],"venv":null,"mode":"debug","adapter":"debugpy"},{"app":"web","kind":"node","role":"service","port":3000,"debug_port":null,"argv":[],"venv":null,"mode":"run","adapter":null}]}"#;
        assert_eq!(
            parse_event(planned),
            Some(Ev::Planned(vec![
                PlannedApp {
                    id: "api".into(),
                    debug: true,
                    adapter: Some("debugpy".into()),
                    debug_port: Some(5678)
                },
                PlannedApp {
                    id: "web".into(),
                    debug: false,
                    adapter: None,
                    debug_port: None
                },
            ]))
        );
        assert_eq!(
            parse_event(r#"{"type":"output","app":"api","stream":"stderr","line":"boom\r"}"#),
            Some(Ev::Output {
                app: "api".into(),
                stderr: true,
                line: "boom".into()
            })
        );
        assert_eq!(
            parse_event(
                r#"{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":42,"root":"/r","cwd":"/r/api","launch_json":null,"config":"x","entry":"/r/api/app.py"}"#
            ),
            Some(Ev::DebugReady(Ready {
                app: "api".into(),
                adapter: "debugpy".into(),
                port: Some(5678),
                cwd: "/r/api".into(),
                root: "/r".into(),
                entry: Some("/r/api/app.py".into()),
                native: None,
            }))
        );
        assert_eq!(
            parse_event(r#"{"type":"exited","app":"api","code":null,"signal":9}"#),
            Some(Ev::Exited {
                app: "api".into(),
                code: None,
                signal: Some(9)
            })
        );
        assert_eq!(
            parse_event(r#"{"type":"fail","app":"api","reason":"exit 1","tail":["x"]}"#),
            Some(Ev::Fail {
                app: "api".into(),
                reason: "exit 1".into()
            })
        );
        assert_eq!(
            parse_event(r#"{"type":"down","restored":["/r/.env"],"errors":[]}"#),
            Some(Ev::Down { errors: vec![] })
        );
        assert_eq!(
            parse_event(r#"{"type":"stopping","signal":"SIGTERM"}"#),
            Some(Ev::Stopping("SIGTERM".into()))
        );
        assert!(matches!(
            parse_event(r#"{"type":"preflight","level":"error","app":"api","text":"no venv"}"#),
            Some(Ev::Note { error: true, .. })
        ));
        // Issei's refusal names no app (`app: null`).
        assert_eq!(
            parse_event(
                r#"{"type":"preflight","level":"error","app":null,"text":"port 8000 twice"}"#
            ),
            Some(Ev::Note {
                text: "error: port 8000 twice".into(),
                error: true
            })
        );
        // Issei 7's own lines, as written.
        let teardown =
            parse_event(r#"{"culprits":["worker"],"reason":"service exited","type":"teardown"}"#);
        assert_eq!(
            teardown.as_ref().and_then(Ev::issei_line),
            Some(("teardown: service exited (worker)".into(), true))
        );
        assert_eq!(
            parse_event(r#"{"culprits":[],"reason":"stopped","type":"teardown"}"#)
                .as_ref()
                .and_then(Ev::issei_line),
            Some(("teardown: stopped".into(), false))
        );
        assert_eq!(
            parse_event(r#"{"errors":[],"restored":2,"type":"down"}"#),
            Some(Ev::Down { errors: vec![] })
        );
        for other in [
            r#"{"type":"spawned","app":"api","pid":7}"#,
            r#"{"type":"up","app":"api"}"#,
            r#"{"type":"done","app":"api"}"#,
            r#"{"type":"all_up"}"#,
            r#"{"type":"env","app":"api","backed_up":true,"policy":"replace","kept":[],"restored_run":null}"#,
            r#"{"type":"pre","app":"api","phase":"start"}"#,
            r#"{"type":"pre","app":"api","phase":"done","ok":false}"#,
            r#"{"type":"launch_json","path":"/r/.vscode/launch.json"}"#,
            r#"{"type":"debug_fail","app":"api","adapter":"debugpy","port":5678,"reason":"x"}"#,
        ] {
            let ev = parse_event(other).unwrap_or_else(|| panic!("{other}"));
            assert!(ev.issei_line().is_some(), "{other}");
        }
        assert_eq!(parse_event(r#"{"type":"something_new"}"#), None);
        assert_eq!(parse_event("not json"), None);
    }

    #[test]
    fn the_log_keeps_state_and_rings_the_lines_in_order() {
        let mut log = LaunchLog::default();
        log.push(Ev::Planned(vec![]));
        for i in 0..LINES_KEPT + 5 {
            log.push(Ev::Output {
                app: "a".into(),
                stderr: false,
                line: i.to_string(),
            });
        }
        log.push(Ev::AllUp);
        let (all, seq) = log.since(0);
        assert_eq!(all.len(), LINES_KEPT + 2);
        assert_eq!(all[0], Ev::Planned(vec![]));
        assert!(matches!(&all[1], Ev::Output { line, .. } if line == "5"));
        assert_eq!(all.last(), Some(&Ev::AllUp));
        let (none, same) = log.since(seq);
        assert!(none.is_empty() && same == seq);
        let (tail, _) = log.since(seq - 2);
        assert_eq!(tail.len(), 2);
    }
}
