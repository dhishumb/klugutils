//! Containers (3.6.0, the containers plan): the running containers of
//! Podman and Docker, a shell inside one in a terminal window ("like
//! ssh"), and `podman machine ssh` into a running Podman VM.
//!
//! `podman` and `docker` are looked up once at startup (launchd gives the
//! daemon a minimal PATH, so the usual install places are tried too); the
//! source is in the root only when at least one was found. A worker
//! thread lists `<engine> ps --format json` (`ps -a` with show-all on, and
//! `podman machine list`) on entry and every 2 s while the source is open,
//! so the panel never waits on a CLI that goes over ssh to a VM. Docker
//! rows whose full id Podman already listed are skipped: Docker can have a
//! context that points at the Podman socket.
//!
//! Enter on a running container opens `<engine> exec -it NAME sh -c …` in
//! a terminal (`terminal.rs`), Ctrl+l its logs, Ctrl+s stops it; with
//! show-all on, Enter or Ctrl+s on a stopped one starts it. Enter on the
//! machine row runs `podman machine ssh NAME`.
//!
//! macOS only, like Tatami: elsewhere `detect` finds nothing.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer};

use super::{Action, Source, SourceId};
use crate::app::Row;
use crate::command::{self, Failure};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Engine {
    Podman,
    Docker,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Podman => "podman",
            Engine::Docker => "docker",
        }
    }
}

/// The engine binaries found on this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Engines {
    pub podman: Option<PathBuf>,
    pub docker: Option<PathBuf>,
}

impl Engines {
    pub fn any(&self) -> bool {
        self.podman.is_some() || self.docker.is_some()
    }

    /// Both found: each row's hint names its engine.
    pub fn both(&self) -> bool {
        self.podman.is_some() && self.docker.is_some()
    }

    pub fn bin(&self, e: Engine) -> Option<&Path> {
        match e {
            Engine::Podman => self.podman.as_deref(),
            Engine::Docker => self.docker.as_deref(),
        }
    }
}

/// The first `name` that `is_exe` accepts among `$PATH`'s directories
/// and the engine's usual install places.
pub fn find_engine(
    e: Engine,
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    is_exe: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = e.name();
    let mut candidates: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).map(|d| d.join(name)).collect())
        .unwrap_or_default();
    match e {
        Engine::Podman => {
            for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/podman/bin"] {
                candidates.push(Path::new(d).join(name));
            }
        }
        Engine::Docker => {
            for d in [
                "/usr/local/bin",
                "/Applications/Docker.app/Contents/Resources/bin",
            ] {
                candidates.push(Path::new(d).join(name));
            }
            if let Some(h) = home {
                candidates.push(h.join(".docker/bin").join(name));
            }
        }
    }
    candidates.into_iter().find(|c| is_exe(c))
}

/// The engines, looked up once per run. None off macOS and Linux (3.38.0).
pub fn detect() -> Engines {
    static FOUND: std::sync::OnceLock<Engines> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            if !cfg!(any(target_os = "macos", target_os = "linux")) {
                return Engines::default();
            }
            let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
            let path = std::env::var_os("PATH");
            let find = |e| find_engine(e, path.as_deref(), home.as_deref(), command::is_executable);
            let found = Engines {
                podman: find(Engine::Podman),
                docker: find(Engine::Docker),
            };
            for (e, p) in [
                (Engine::Podman, &found.podman),
                (Engine::Docker, &found.docker),
            ] {
                match p {
                    Some(p) => say!("containers: found {}", p.display()),
                    None => say!("containers: no {} found", e.name()),
                }
            }
            if !found.any() {
                say!("containers: neither podman nor docker found; the Containers source is off");
            }
            found
        })
        .clone()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub engine: Engine,
    /// The full id (64 hex characters).
    pub id: String,
    pub name: String,
    /// The image as the engine lists it.
    pub image: String,
    pub running: bool,
    /// What the row shows: `Up 16 hours`, `Exited 18 h ago`, `Exited`.
    pub status: String,
    /// When it started (unix seconds), for the running ones' order.
    pub started: i64,
    /// When it was created, for the stopped ones' order.
    pub created: i64,
}

/// One listing from the worker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// Merged, deduplicated and sorted (`merge`).
    pub containers: Vec<Container>,
    /// Running Podman machines.
    pub machines: Vec<String>,
    /// Why the listing is short (`podman is not running`), for the footer.
    pub error: Option<String>,
}

/// A number, or a string holding one (older engines), or anything else as 0.
fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PodmanPs {
    id: String,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    image: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: String,
    #[serde(default, deserialize_with = "lenient_i64")]
    exited_at: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    started_at: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    created: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DockerPs {
    #[serde(rename = "ID")]
    id: String,
    #[serde(default)]
    names: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PodmanMachine {
    name: String,
    #[serde(default)]
    running: bool,
}

/// `just now` or `18 h ago` (`notes::age`'s units).
fn ago(secs: i64) -> String {
    if secs < 60 {
        "just now".into()
    } else {
        format!("{} ago", super::notes::age(secs as u64))
    }
}

/// Exits further back than this are not real times (a container that
/// never ran reports year 1, `292 years ago`).
const NOT_A_TIME: i64 = 100 * 365 * 86_400;

/// The status a stopped container shows: `Exited 18 h ago` (no age when
/// the exit time is not a real one), `Created`, or the engine's own text.
fn stopped_status(state: &str, exited_secs_ago: Option<i64>, engine_status: &str) -> String {
    match state {
        "exited" | "stopped" => match exited_secs_ago {
            Some(s) if (0..NOT_A_TIME).contains(&s) => format!("Exited {}", ago(s)),
            _ => "Exited".into(),
        },
        "created" | "configured" => "Created".into(),
        _ => engine_status.to_string(),
    }
}

/// `podman ps [-a] --format json`, at `now` (unix seconds).
pub fn parse_podman(json: &str, now: i64) -> Result<Vec<Container>, String> {
    let wire: Vec<PodmanPs> = serde_json::from_str(json).map_err(|e| format!("podman ps: {e}"))?;
    Ok(wire
        .into_iter()
        .map(|c| {
            let running = c.state == "running";
            let status = if running {
                c.status.clone()
            } else {
                let ago = (c.exited_at > 0).then(|| now - c.exited_at);
                stopped_status(&c.state, ago, &c.status)
            };
            Container {
                engine: Engine::Podman,
                name: c.names.first().cloned().unwrap_or_else(|| short_id(&c.id)),
                id: c.id,
                image: c.image,
                running,
                status,
                started: c.started_at,
                created: c.created,
            }
        })
        .collect())
}

/// Docker's rough durations (`16 hours`, `About an hour`, `Less than a
/// second`, `3 days (healthy)`) in seconds.
fn docker_duration(s: &str) -> Option<i64> {
    let s = s.split(" (").next()?.trim();
    let s = s.strip_suffix(" ago").unwrap_or(s).to_lowercase();
    match s.as_str() {
        "less than a second" => return Some(0),
        "about a minute" => return Some(60),
        "about an hour" => return Some(3_600),
        _ => {}
    }
    let (n, unit) = s.split_once(' ')?;
    let n: i64 = n.parse().ok()?;
    let unit = unit.trim().trim_end_matches('s');
    let mult = match unit {
        "second" => 1,
        "minute" => 60,
        "hour" => 3_600,
        "day" => 86_400,
        "week" => 604_800,
        "month" => 2_592_000,
        "year" => 31_536_000,
        _ => return None,
    };
    Some(n * mult)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Docker's `CreatedAt` (`2026-10-17 13:49:42 -0400 EDT`) as unix seconds.
fn docker_time(s: &str) -> Option<i64> {
    let mut parts = s.split_whitespace();
    let date: Vec<i64> = parts
        .next()?
        .split('-')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let time: Vec<i64> = parts
        .next()?
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let (&[y, mo, d], &[h, mi, sec]) = (date.as_slice(), time.as_slice()) else {
        return None;
    };
    let offset = parts.next().and_then(|o| {
        let sign = if o.starts_with('-') { -1 } else { 1 };
        let digits = o.trim_start_matches(['+', '-']);
        let n: i64 = digits.parse().ok()?;
        Some(sign * ((n / 100) * 3_600 + (n % 100) * 60))
    });
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3_600 + mi * 60 + sec - offset.unwrap_or(0))
}

/// `docker ps [-a] --no-trunc --format '{{json .}}'` (one object per
/// line), at `now`. Docker gives no start time; a running container's is
/// `now` less its `Up …` duration.
pub fn parse_docker(lines: &str, now: i64) -> Result<Vec<Container>, String> {
    lines
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let c: DockerPs = serde_json::from_str(l).map_err(|e| format!("docker ps: {e}"))?;
            let created = docker_time(&c.created_at).unwrap_or(0);
            let running = c.state == "running";
            let (status, started) = if running {
                let up = c.status.strip_prefix("Up ").and_then(docker_duration);
                (c.status.clone(), up.map_or(created, |s| now - s))
            } else {
                // `Exited (0) 19 hours ago`
                let ago = c
                    .status
                    .split_once(") ")
                    .and_then(|(_, rest)| docker_duration(rest));
                (stopped_status(&c.state, ago, &c.status), created)
            };
            let name = c.names.split(',').next().unwrap_or("").trim().to_string();
            Ok(Container {
                engine: Engine::Docker,
                name: if name.is_empty() {
                    short_id(&c.id)
                } else {
                    name
                },
                id: c.id,
                image: c.image,
                running,
                status,
                started,
                created,
            })
        })
        .collect()
}

/// `podman machine list --format json`: the running machines' names.
pub fn parse_machines(json: &str) -> Result<Vec<String>, String> {
    let wire: Vec<PodmanMachine> =
        serde_json::from_str(json).map_err(|e| format!("podman machine list: {e}"))?;
    Ok(wire
        .into_iter()
        .filter(|m| m.running)
        .map(|m| m.name)
        .collect())
}

/// Podman's rows, then Docker's that Podman did not already list (same
/// full id); only running ones unless `show_all`. Running first, newest
/// started first; then stopped, newest created first.
pub fn merge(podman: Vec<Container>, docker: Vec<Container>, show_all: bool) -> Vec<Container> {
    let seen: HashSet<String> = podman.iter().map(|c| c.id.clone()).collect();
    let mut all: Vec<Container> = podman
        .into_iter()
        .chain(docker.into_iter().filter(|c| !seen.contains(&c.id)))
        .filter(|c| show_all || c.running)
        .collect();
    all.sort_by(|a, b| {
        b.running
            .cmp(&a.running)
            .then_with(|| {
                if a.running {
                    b.started.cmp(&a.started)
                } else {
                    b.created.cmp(&a.created)
                }
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    all
}

fn short_id(id: &str) -> String {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.chars().take(12).collect()
}

/// The image as a row shows it: no registry host, no `@sha256:` digest,
/// no Docker Hub `library/`; `repo:tag` kept. A bare digest shows its
/// first 12 hex characters.
pub fn short_image(image: &str) -> String {
    let is_hex = |s: &str| s.len() >= 12 && s.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(d) = image.strip_prefix("sha256:") {
        return short_id(d);
    }
    if is_hex(image) {
        return short_id(image);
    }
    let no_digest = image.split('@').next().unwrap_or(image);
    let path = match no_digest.split_once('/') {
        Some((first, rest)) if first.contains(['.', ':']) || first == "localhost" => rest,
        _ => no_digest,
    };
    path.strip_prefix("library/").unwrap_or(path).to_string()
}

/// A row id for a container: its id's first 16 hex digits.
pub fn container_row_id(id: &str) -> u64 {
    id.get(..16)
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .unwrap_or_else(|| fnv(id))
}

/// A row id for a machine row.
fn machine_row_id(name: &str) -> u64 {
    fnv(&format!("machine:{name}"))
}

/// The dim "no running containers" line shown above a machine row.
pub const INFO_ROW: u64 = u64::MAX;

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What a row is, for the keys and the footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Running,
    Stopped,
    Machine,
    Info,
}

/// What a key on a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerOp {
    /// `exec -it NAME sh -c …` in a terminal.
    Shell {
        engine: Engine,
        name: String,
    },
    /// `logs -f --tail 200 NAME` in a terminal.
    Logs {
        engine: Engine,
        name: String,
    },
    Stop {
        engine: Engine,
        name: String,
    },
    Start {
        engine: Engine,
        name: String,
    },
    /// `podman machine ssh NAME` in a terminal.
    MachineSsh {
        name: String,
    },
}

/// What runs inside the container: bash when it has one, else sh.
const SHELL: &str = "command -v bash >/dev/null && exec bash || exec sh";

impl ContainerOp {
    /// A terminal title and the argv to run in it (None: not a terminal op,
    /// or the engine is missing).
    pub fn terminal_command(&self, engines: &Engines) -> Option<(String, Vec<String>)> {
        let bin = |e: Engine| engines.bin(e).map(|p| p.to_string_lossy().into_owned());
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self {
            ContainerOp::Shell { engine, name } => {
                let mut argv = vec![bin(*engine)?];
                argv.extend(v(&["exec", "-it", name, "sh", "-c", SHELL]));
                Some((name.clone(), argv))
            }
            ContainerOp::Logs { engine, name } => {
                let mut argv = vec![bin(*engine)?];
                argv.extend(v(&["logs", "-f", "--tail", "200", name]));
                Some((format!("{name} logs"), argv))
            }
            ContainerOp::MachineSsh { name } => {
                let mut argv = vec![bin(Engine::Podman)?];
                argv.extend(v(&["machine", "ssh", name]));
                Some((name.clone(), argv))
            }
            ContainerOp::Stop { .. } | ContainerOp::Start { .. } => None,
        }
    }
}

/// How long one listing command may take (`ps` goes over ssh to the VM).
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// `stop` waits out the container's grace period (10 s) before killing.
const ACT_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the worker re-lists while the source is open.
pub const REFRESH: Duration = Duration::from_secs(2);

/// The footer's line for a failed `engine` command: `podman is not
/// running` when it could not reach its daemon or VM, else its first
/// stderr line.
pub fn failure_text(engine: Engine, f: &Failure) -> String {
    let e = engine.name();
    match f {
        Failure::TimedOut => format!("{e} did not answer"),
        // Containers never cancels a call (`command::run_with` only).
        Failure::Cancelled => format!("{e}: cancelled"),
        Failure::Spawn(err) => format!("{e}: {err}"),
        Failure::Exit(err) => {
            let lower = err.to_lowercase();
            let down = [
                "cannot connect",
                "failed to connect",
                "unable to connect",
                "is the docker daemon running",
                "connection refused",
            ];
            if err.trim().is_empty() || down.iter().any(|d| lower.contains(d)) {
                format!("{e} is not running")
            } else {
                f.first_line().to_string()
            }
        }
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// List every engine (blocking; the worker runs it). Also returns
/// Docker's error when Podman worked, which stays out of the footer.
pub fn list(engines: &Engines, show_all: bool) -> (Listing, Option<String>) {
    let now = unix_now();
    let ps = |e: Engine, bin: &Path| -> Result<Vec<Container>, String> {
        let mut args = vec!["ps"];
        if show_all {
            args.push("-a");
        }
        match e {
            Engine::Podman => args.extend(["--format", "json"]),
            Engine::Docker => args.extend(["--no-trunc", "--format", "{{json .}}"]),
        }
        let out = command::run(bin, &args, LIST_TIMEOUT).map_err(|f| failure_text(e, &f))?;
        match e {
            Engine::Podman => parse_podman(&out, now),
            Engine::Docker => parse_docker(&out, now),
        }
    };
    // The three commands run side by side: each takes 0.3-0.7 s (Podman's
    // go over ssh to its VM), so one after another a stop's result took up
    // to 3 s to show.
    let (podman, docker, machines) = std::thread::scope(|s| {
        let podman = s.spawn(|| engines.podman.as_deref().map(|b| ps(Engine::Podman, b)));
        let docker = s.spawn(|| engines.docker.as_deref().map(|b| ps(Engine::Docker, b)));
        let machines = engines
            .podman
            .as_deref()
            .and_then(|b| {
                command::run(b, &["machine", "list", "--format", "json"], LIST_TIMEOUT).ok()
            })
            .and_then(|out| parse_machines(&out).ok())
            .unwrap_or_default();
        let join = |h: std::thread::ScopedJoinHandle<'_, _>| h.join().unwrap_or(None);
        (join(podman), join(docker), machines)
    });
    let (p_rows, p_err) = match podman {
        Some(Ok(r)) => (r, None),
        Some(Err(e)) => (Vec::new(), Some(e)),
        None => (Vec::new(), None),
    };
    let (d_rows, d_err) = match docker {
        Some(Ok(r)) => (r, None),
        Some(Err(e)) => (Vec::new(), Some(e)),
        None => (Vec::new(), None),
    };
    // Docker's failure reaches the footer only when there is no Podman.
    let (error, quiet) = match (engines.podman.is_some(), p_err, d_err) {
        (true, Some(p), _) => (Some(p), None),
        (true, None, d) => (None, d),
        (false, _, d) => (d, None),
    };
    (
        Listing {
            containers: merge(p_rows, d_rows, show_all),
            machines,
            error,
        },
        quiet,
    )
}

/// Run a stop or start; the footer's line.
pub fn act(engines: &Engines, op: &ContainerOp) -> String {
    let (engine, name, verb, done) = match op {
        ContainerOp::Stop { engine, name } => (*engine, name, "stop", "stopped"),
        ContainerOp::Start { engine, name } => (*engine, name, "start", "started"),
        _ => return String::new(),
    };
    let Some(bin) = engines.bin(engine) else {
        return format!("{} is not installed", engine.name());
    };
    let msg = match command::run(bin, &[verb, name], ACT_TIMEOUT) {
        Ok(_) => format!("{done} {name}"),
        Err(f) => format!("{verb} {name} failed: {}", failure_text(engine, &f)),
    };
    say!("containers: {msg}");
    msg
}

/// What the worker sends the panel.
#[derive(Debug)]
pub enum Update {
    Listing {
        show_all: bool,
        listing: Listing,
    },
    /// A stop or start finished: the footer's line.
    Status(String),
}

enum Cmd {
    /// Some(show_all): list now and every `REFRESH`; None: stop listing.
    Watch(Option<bool>),
    /// List now (while watching).
    Now,
}

/// The listing thread and its channels.
pub struct Worker {
    tx: Sender<Cmd>,
    updates_tx: Sender<Update>,
    rx: Receiver<Update>,
    watching: Option<bool>,
    engines: Engines,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Worker {
    pub fn start(engines: Engines, repaint: Arc<dyn Fn() + Send + Sync>) -> Worker {
        let (tx, cmds) = mpsc::channel::<Cmd>();
        let (updates_tx, rx) = mpsc::channel::<Update>();
        let out = updates_tx.clone();
        let wake = repaint.clone();
        let eng = engines.clone();
        std::thread::Builder::new()
            .name("containers".into())
            .spawn(move || worker_loop(&eng, &cmds, &out, &*wake))
            .expect("spawn containers thread");
        Worker {
            tx,
            updates_tx,
            rx,
            watching: None,
            engines,
            repaint,
        }
    }

    /// Start (Some(show_all)) or stop (None) the periodic listing; a
    /// change of `show_all` lists at once.
    pub fn watch(&mut self, w: Option<bool>) {
        if self.watching != w {
            self.watching = w;
            let _ = self.tx.send(Cmd::Watch(w));
        }
    }

    pub fn refresh_now(&self) {
        let _ = self.tx.send(Cmd::Now);
    }

    /// Stop or start on its own thread; the result comes back as
    /// `Update::Status`, followed by a fresh listing.
    pub fn act(&self, op: ContainerOp) {
        let engines = self.engines.clone();
        let out = self.updates_tx.clone();
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let msg = act(&engines, &op);
            let _ = out.send(Update::Status(msg));
            let _ = tx.send(Cmd::Now);
            repaint();
        });
    }

    pub fn try_recv(&self) -> Option<Update> {
        self.rx.try_recv().ok()
    }
}

fn worker_loop(engines: &Engines, cmds: &Receiver<Cmd>, out: &Sender<Update>, repaint: &dyn Fn()) {
    let mut watching: Option<bool> = None;
    // When the next listing is due (None while watching: now).
    let mut next: Option<Instant> = None;
    // Docker's failure, logged once per open while Podman works.
    let mut docker_logged: Option<String> = None;
    // The footer's error, logged when it changes.
    let mut error_logged: Option<String> = None;
    loop {
        let cmd = match (watching, next) {
            (None, _) => match cmds.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            },
            (Some(_), Some(at)) => {
                match cmds.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            (Some(_), None) => None,
        };
        match cmd {
            Some(Cmd::Watch(w)) => {
                if watching.is_none() {
                    docker_logged = None;
                    error_logged = None;
                }
                watching = w;
                next = None;
                continue;
            }
            Some(Cmd::Now) => {
                next = None;
                continue;
            }
            None => {}
        }
        let Some(show_all) = watching else {
            continue;
        };
        let (listing, quiet) = list(engines, show_all);
        if let Some(d) = quiet
            && docker_logged.as_deref() != Some(d.as_str())
        {
            say!("containers: docker: {d} (podman works; not shown)");
            docker_logged = Some(d);
        }
        if listing.error != error_logged {
            match &listing.error {
                Some(e) => say!("containers: {e}"),
                None if error_logged.is_some() => say!("containers: listing again"),
                None => {}
            }
            error_logged = listing.error.clone();
        }
        if out.send(Update::Listing { show_all, listing }).is_err() {
            return;
        }
        repaint();
        next = Some(Instant::now() + REFRESH);
    }
}

pub struct ContainersSource {
    engines: Engines,
    listing: Listing,
    /// A listing has arrived since the source was opened.
    loaded: bool,
    /// Stopped containers are listed too (config `containers_show_all`).
    pub show_all: bool,
    worker: Option<Worker>,
}

impl ContainersSource {
    pub fn new(engines: Engines) -> ContainersSource {
        ContainersSource {
            engines,
            listing: Listing::default(),
            loaded: false,
            show_all: false,
            worker: None,
        }
    }

    #[cfg(test)]
    pub fn with_listing(engines: Engines, listing: Listing, show_all: bool) -> ContainersSource {
        ContainersSource {
            engines,
            listing,
            loaded: true,
            show_all,
            worker: None,
        }
    }

    pub fn engines(&self) -> &Engines {
        &self.engines
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.listing.error.as_deref()
    }

    /// Opening the source: forget the old rows (`loading…` until the
    /// worker's first listing) and ask for one now.
    pub fn reset(&mut self) {
        self.listing = Listing::default();
        self.loaded = false;
        if let Some(w) = &self.worker {
            w.refresh_now();
        }
    }

    /// Show-all changed: going back to running only drops the stopped
    /// rows at once; the worker re-lists either way.
    pub fn set_show_all(&mut self, on: bool) {
        self.show_all = on;
        if !on {
            self.listing.containers.retain(|c| c.running);
        }
    }

    /// Keep listing (`Some(show_all)`) or stop. Starts the worker the
    /// first time it is wanted.
    pub fn watch(&mut self, want: bool, repaint: impl FnOnce() -> Arc<dyn Fn() + Send + Sync>) {
        if !want && self.worker.is_none() {
            return;
        }
        let show_all = self.show_all;
        let engines = self.engines.clone();
        let w = self
            .worker
            .get_or_insert_with(|| Worker::start(engines, repaint()));
        w.watch(want.then_some(show_all));
    }

    /// The worker's news: listings (those for the current show-all
    /// setting) are applied; status lines are returned for the footer.
    pub fn receive(&mut self) -> Vec<String> {
        let mut status = Vec::new();
        let Some(w) = &self.worker else {
            return status;
        };
        let mut updates = Vec::new();
        while let Some(u) = w.try_recv() {
            updates.push(u);
        }
        for u in updates {
            match u {
                Update::Listing { show_all, listing } if show_all == self.show_all => {
                    self.apply(listing);
                }
                Update::Listing { .. } => {}
                Update::Status(s) => status.push(s),
            }
        }
        status
    }

    /// Take in a listing. One that failed (Podman did not answer in time,
    /// as happens under load or while a container stops) keeps the rows of
    /// the last good one and only brings its error to the footer, so the
    /// list does not flash empty and the highlight does not jump to another
    /// row under the user's next key. Reopening the source starts afresh.
    fn apply(&mut self, listing: Listing) {
        if listing.error.is_some() && listing.containers.is_empty() && self.loaded {
            self.listing.error = listing.error;
            return;
        }
        self.listing = listing;
        self.loaded = true;
    }

    /// Stop or start (on a thread).
    pub fn act(&self, op: ContainerOp) {
        if let Some(w) = &self.worker {
            w.act(op);
        }
    }

    fn container(&self, row_id: u64) -> Option<&Container> {
        self.listing
            .containers
            .iter()
            .find(|c| container_row_id(&c.id) == row_id)
    }

    fn machine(&self, row_id: u64) -> Option<&String> {
        self.listing
            .machines
            .iter()
            .find(|m| machine_row_id(m) == row_id)
    }

    pub fn kind(&self, row_id: u64) -> Option<RowKind> {
        if row_id == INFO_ROW {
            return Some(RowKind::Info);
        }
        if let Some(c) = self.container(row_id) {
            return Some(if c.running {
                RowKind::Running
            } else {
                RowKind::Stopped
            });
        }
        self.machine(row_id).map(|_| RowKind::Machine)
    }

    /// Ctrl+l: the container's logs.
    pub fn logs_op(&self, row_id: u64) -> Option<ContainerOp> {
        self.container(row_id).map(|c| ContainerOp::Logs {
            engine: c.engine,
            name: c.name.clone(),
        })
    }

    /// Ctrl+s: stop a running container, start a stopped one.
    pub fn stop_op(&self, row_id: u64) -> Option<ContainerOp> {
        self.container(row_id).map(|c| {
            let (engine, name) = (c.engine, c.name.clone());
            if c.running {
                ContainerOp::Stop { engine, name }
            } else {
                ContainerOp::Start { engine, name }
            }
        })
    }

    /// The dim line for an empty list.
    pub fn empty_line(&self) -> &'static str {
        if self.show_all {
            "no containers"
        } else {
            "no running containers"
        }
    }

    fn hint_for(&self, c: &Container) -> String {
        let mut parts = vec![short_image(&c.image), c.status.clone()];
        if self.engines.both() {
            parts.push(c.engine.name().into());
        }
        parts.join("   ")
    }
}

impl Source for ContainersSource {
    fn id(&self) -> SourceId {
        SourceId::Containers
    }

    fn name(&self) -> &str {
        "Containers"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    fn hint(&self) -> String {
        if self.show_all {
            "Search Containers (all)".into()
        } else {
            "Search Containers".into()
        }
    }

    /// Name, image or id prefix; the machine row by its name or
    /// `podman machine`.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let line = |text: String, hint: String, id: u64| Row::Line {
            source: SourceId::Containers,
            text,
            hint,
            id,
        };
        let mut rows: Vec<Row> = self
            .listing
            .containers
            .iter()
            .filter(|c| {
                super::matches(&c.name, &q)
                    || super::matches(&c.image, &q)
                    || (!q.is_empty() && c.id.starts_with(&q))
            })
            .map(|c| line(c.name.clone(), self.hint_for(c), container_row_id(&c.id)))
            .collect();
        let machines: Vec<Row> = self
            .listing
            .machines
            .iter()
            .filter(|m| super::matches(m, &q) || super::matches("podman machine", &q))
            .map(|m| {
                line(
                    "podman machine".into(),
                    format!("{m}   running"),
                    machine_row_id(m),
                )
            })
            .collect();
        if q.is_empty() && rows.is_empty() && !machines.is_empty() {
            rows.push(line(String::new(), self.empty_line().into(), INFO_ROW));
        }
        rows.extend(machines);
        rows
    }

    fn activate(&self, row: &Row) -> Action {
        let Row::Line {
            source: SourceId::Containers,
            id,
            ..
        } = row
        else {
            return Action::Nothing;
        };
        if let Some(c) = self.container(*id) {
            let (engine, name) = (c.engine, c.name.clone());
            return Action::Container(if c.running {
                ContainerOp::Shell { engine, name }
            } else {
                ContainerOp::Start { engine, name }
            });
        }
        match self.machine(*id) {
            Some(m) => Action::Container(ContainerOp::MachineSsh { name: m.clone() }),
            None => Action::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real `podman ps -a --format json` (2026-10-28, Podman 6.1.4), four
    /// of the eleven containers, labels cut to one each.
    const PODMAN_PS_A: &str = include_str!("testdata/podman-ps-a.json");
    /// Real `podman ps --format json` from the same minute.
    const PODMAN_PS: &str = include_str!("testdata/podman-ps.json");
    /// Real `podman machine list --format json`, plus a stopped machine.
    const MACHINES: &str = include_str!("testdata/podman-machine-list.json");
    /// Real `docker ps -a --no-trunc --format '{{json .}}'` lines (Docker
    /// 29.8 through its `podman` context, so the ids are Podman's), plus
    /// two Docker-only lines of the same shape (`redis-cache`, `one-shot`;
    /// Docker Desktop was not running).
    const DOCKER_PS_A: &str = include_str!("testdata/docker-ps-a.jsonl");

    /// 2026-10-28 20:40 UTC: postgres exited 66 541 s before.
    const NOW: i64 = 1_793_220_000;

    fn both() -> Engines {
        Engines {
            podman: Some("/opt/homebrew/bin/podman".into()),
            docker: Some("/usr/local/bin/docker".into()),
        }
    }

    fn podman_only() -> Engines {
        Engines {
            docker: None,
            ..both()
        }
    }

    fn source(engines: Engines, show_all: bool) -> ContainersSource {
        let p = parse_podman(PODMAN_PS_A, NOW).unwrap();
        let d = if engines.docker.is_some() {
            parse_docker(DOCKER_PS_A, NOW).unwrap()
        } else {
            Vec::new()
        };
        let listing = Listing {
            containers: merge(p, d, show_all),
            machines: parse_machines(MACHINES).unwrap(),
            error: None,
        };
        ContainersSource::with_listing(engines, listing, show_all)
    }

    fn lines(rows: &[Row]) -> Vec<(String, String)> {
        rows.iter()
            .map(|r| match r {
                Row::Line { text, hint, .. } => (text.clone(), hint.clone()),
                _ => panic!("container rows are lines"),
            })
            .collect()
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn running_only_by_default_with_the_machine_last() {
        let rows = lines(&source(podman_only(), false).rows(0, ""));
        assert_eq!(
            rows,
            [
                pair("searxng", "searxng/searxng:latest   Up 16 hours"),
                pair("podman machine", "podman-machine-default   running"),
            ],
            "no stopped container, and the stopped machine is not listed"
        );
        // `podman ps` (no -a) gives the same running set.
        let running = merge(parse_podman(PODMAN_PS, NOW).unwrap(), Vec::new(), false);
        assert_eq!(
            running.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["searxng"]
        );
    }

    #[test]
    fn show_all_lists_stopped_ones_after_the_running_ones() {
        let rows = lines(&source(podman_only(), true).rows(0, ""));
        assert_eq!(
            rows,
            [
                pair("searxng", "searxng/searxng:latest   Up 16 hours"),
                pair(
                    "cfaas-agentcore-addition",
                    "cfaas-agents:cfaas_addition   Exited"
                ),
                pair("cfaas-postgres", "postgres   Exited 18 h ago"),
                // ExitedAt -62135596800: "292 years ago" shows no age.
                pair("cfaas-package-index", "docker/library/python   Exited"),
                pair("podman machine", "podman-machine-default   running"),
            ]
        );
        assert_eq!(
            source(podman_only(), true).hint(),
            "Search Containers (all)"
        );
        assert_eq!(source(podman_only(), false).hint(), "Search Containers");
    }

    #[test]
    fn docker_rows_with_a_podman_id_are_skipped_and_engines_named() {
        let src = source(both(), true);
        let rows = lines(&src.rows(0, ""));
        assert_eq!(
            rows,
            [
                // Up About an hour: started after searxng.
                pair("redis-cache", "redis:7-alpine   Up About an hour   docker"),
                pair("searxng", "searxng/searxng:latest   Up 16 hours   podman"),
                pair("one-shot", "25a89970a832   Exited 3 d ago   docker"),
                pair(
                    "cfaas-agentcore-addition",
                    "cfaas-agents:cfaas_addition   Exited   podman"
                ),
                pair("cfaas-postgres", "postgres   Exited 18 h ago   podman"),
                pair(
                    "cfaas-package-index",
                    "docker/library/python   Exited   podman"
                ),
                pair("podman machine", "podman-machine-default   running"),
            ],
            "searxng and cfaas-postgres came from both CLIs; Podman's are kept"
        );
    }

    #[test]
    fn image_names_are_shortened() {
        assert_eq!(
            short_image("docker.io/searxng/searxng:latest"),
            "searxng/searxng:latest"
        );
        assert_eq!(
            short_image("docker.io/library/postgres@sha256:b0f9560a2de083e2cc"),
            "postgres"
        );
        assert_eq!(
            short_image("localhost/cfaas-agents:cfaas_addition"),
            "cfaas-agents:cfaas_addition"
        );
        assert_eq!(short_image("myreg:5000/team/app:1.2"), "team/app:1.2");
        assert_eq!(short_image("redis:7-alpine"), "redis:7-alpine");
        assert_eq!(
            short_image("sha256:25a89970a83255ae96484d709005bb35aa71f7455f941bc1634514f31c5d5c62"),
            "25a89970a832"
        );
        assert_eq!(
            short_image("25a89970a83255ae96484d709005bb35aa71f7455f941bc1634514f31c5d5c62"),
            "25a89970a832"
        );
    }

    #[test]
    fn query_hits_name_image_and_id_prefix() {
        let src = source(both(), true);
        let names = |q: &str| {
            lines(&src.rows(0, q))
                .into_iter()
                .map(|l| l.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("SEARX"), ["searxng"]);
        assert_eq!(names("postgres"), ["cfaas-postgres"], "image and name");
        assert_eq!(names("python"), ["cfaas-package-index"], "image");
        assert_eq!(names("a1efc3"), ["cfaas-postgres"], "id prefix");
        assert_eq!(names("efc3"), Vec::<String>::new(), "not an id infix");
        assert_eq!(names("machine"), ["podman machine"]);
        assert_eq!(names("default"), ["podman machine"]);
    }

    #[test]
    fn actions_for_each_row_kind() {
        let src = source(both(), true);
        let rows = src.rows(0, "");
        let id = |r: &Row| match r {
            Row::Line { id, .. } => *id,
            _ => unreachable!(),
        };
        let by_name = |n: &str| {
            rows.iter()
                .find(|r| matches!(r, Row::Line { text, .. } if text == n))
                .unwrap()
        };
        let searxng = by_name("searxng");
        let pg = by_name("cfaas-postgres");
        let machine = by_name("podman machine");
        let shell = ContainerOp::Shell {
            engine: Engine::Podman,
            name: "searxng".into(),
        };
        assert_eq!(src.activate(searxng), Action::Container(shell.clone()));
        assert_eq!(src.kind(id(searxng)), Some(RowKind::Running));
        assert_eq!(
            src.stop_op(id(searxng)),
            Some(ContainerOp::Stop {
                engine: Engine::Podman,
                name: "searxng".into()
            })
        );
        // A stopped container: Enter and Ctrl+s both start it.
        let start = ContainerOp::Start {
            engine: Engine::Podman,
            name: "cfaas-postgres".into(),
        };
        assert_eq!(src.activate(pg), Action::Container(start.clone()));
        assert_eq!(src.stop_op(id(pg)), Some(start));
        assert_eq!(src.kind(id(pg)), Some(RowKind::Stopped));
        assert_eq!(
            src.activate(by_name("redis-cache")),
            Action::Container(ContainerOp::Shell {
                engine: Engine::Docker,
                name: "redis-cache".into()
            })
        );
        // The machine: ssh, no stop, no logs.
        assert_eq!(
            src.activate(machine),
            Action::Container(ContainerOp::MachineSsh {
                name: "podman-machine-default".into()
            })
        );
        assert_eq!(src.kind(id(machine)), Some(RowKind::Machine));
        assert_eq!(src.stop_op(id(machine)), None);
        assert_eq!(src.logs_op(id(machine)), None);
        // What the terminal runs.
        let (title, argv) = shell.terminal_command(src.engines()).unwrap();
        assert_eq!(title, "searxng");
        assert_eq!(
            argv,
            [
                "/opt/homebrew/bin/podman",
                "exec",
                "-it",
                "searxng",
                "sh",
                "-c",
                "command -v bash >/dev/null && exec bash || exec sh"
            ]
        );
        let (title, argv) = src
            .logs_op(id(searxng))
            .unwrap()
            .terminal_command(src.engines())
            .unwrap();
        assert_eq!(title, "searxng logs");
        assert_eq!(argv[1..], ["logs", "-f", "--tail", "200", "searxng"]);
        let (_, argv) = ContainerOp::MachineSsh {
            name: "podman-machine-default".into(),
        }
        .terminal_command(src.engines())
        .unwrap();
        assert_eq!(
            argv,
            [
                "/opt/homebrew/bin/podman",
                "machine",
                "ssh",
                "podman-machine-default"
            ]
        );
    }

    #[test]
    fn the_empty_list_line() {
        let mut listing = Listing {
            machines: vec!["podman-machine-default".into()],
            ..Listing::default()
        };
        let src = ContainersSource::with_listing(podman_only(), listing.clone(), false);
        let rows = src.rows(0, "");
        assert_eq!(
            lines(&rows),
            [
                pair("", "no running containers"),
                pair("podman machine", "podman-machine-default   running"),
            ]
        );
        assert_eq!(src.activate(&rows[0]), Action::Nothing);
        assert_eq!(src.kind(INFO_ROW), Some(RowKind::Info));
        assert!(src.rows(0, "x").is_empty(), "a query never shows it");
        // Nothing at all: no rows (the panel draws the empty line itself).
        listing.machines.clear();
        let src = ContainersSource::with_listing(podman_only(), listing, true);
        assert!(src.rows(0, "").is_empty());
        assert_eq!(src.empty_line(), "no containers");
    }

    #[test]
    fn docker_times_and_durations() {
        // 2026-10-17 13:49:42 -0400 = 17:49:42 UTC.
        assert_eq!(
            docker_time("2026-10-17 13:49:42 -0400 EDT"),
            Some(1_792_259_382)
        );
        assert_eq!(docker_time("1970-01-01 00:00:00 +0000 UTC"), Some(0));
        assert_eq!(docker_time("garbage"), None);
        assert_eq!(docker_duration("16 hours"), Some(16 * 3_600));
        assert_eq!(docker_duration("About an hour"), Some(3_600));
        assert_eq!(docker_duration("3 minutes (healthy)"), Some(180));
        assert_eq!(docker_duration("19 hours ago"), Some(19 * 3_600));
        assert_eq!(docker_duration("Less than a second"), Some(0));
        assert_eq!(docker_duration("292 years ago"), Some(292 * 31_536_000));
        assert_eq!(docker_duration("soon"), None);
    }

    #[test]
    fn failures_read_as_not_running_or_the_first_line() {
        let exit = |s: &str| Failure::Exit(s.into());
        assert_eq!(
            failure_text(
                Engine::Docker,
                &exit(
                    "failed to connect to the docker API at unix:///Users/me/.docker/run/docker.sock; \
                     check if the path is correct and if the daemon is running"
                )
            ),
            "docker is not running"
        );
        assert_eq!(
            failure_text(
                Engine::Podman,
                &exit(
                    "Cannot connect to Podman. Please verify your connection to the Linux system"
                )
            ),
            "podman is not running"
        );
        assert_eq!(
            failure_text(Engine::Podman, &exit("\nError: unknown flag: --x\n")),
            "Error: unknown flag: --x"
        );
        assert_eq!(
            failure_text(Engine::Podman, &Failure::TimedOut),
            "podman did not answer"
        );
    }

    #[test]
    fn engine_lookup_and_absence() {
        let path = std::env::join_paths(["/a", "/b"]).unwrap();
        let home = Path::new("/Users/me");
        let only = |want: &'static str| move |p: &Path| p == Path::new(want);
        assert_eq!(
            find_engine(
                Engine::Podman,
                None,
                Some(home),
                only("/opt/podman/bin/podman")
            ),
            Some(PathBuf::from("/opt/podman/bin/podman"))
        );
        assert_eq!(
            find_engine(
                Engine::Docker,
                Some(&path),
                Some(home),
                only("/Applications/Docker.app/Contents/Resources/bin/docker")
            ),
            Some(PathBuf::from(
                "/Applications/Docker.app/Contents/Resources/bin/docker"
            )),
            "launchd's PATH lacks Docker.app"
        );
        assert_eq!(
            find_engine(
                Engine::Docker,
                None,
                Some(home),
                only("/Users/me/.docker/bin/docker")
            ),
            Some(PathBuf::from("/Users/me/.docker/bin/docker"))
        );
        assert_eq!(
            find_engine(Engine::Podman, Some(&path), Some(home), only("/b/podman")),
            Some(PathBuf::from("/b/podman"))
        );
        assert_eq!(
            find_engine(Engine::Podman, Some(&path), Some(home), |_| false),
            None
        );
        assert!(!Engines::default().any());
    }

    #[test]
    fn row_ids_are_stable_and_distinct() {
        let a =
            container_row_id("b25e7f95aef9d8cd875e928e0fe5b852c734430458257fc3d66646fa89bbdcc6");
        assert_eq!(a, 0xb25e_7f95_aef9_d8cd);
        assert_ne!(a, machine_row_id("podman-machine-default"));
        assert_ne!(container_row_id("short"), INFO_ROW);
    }

    /// `list` with fake engines that each take 0.5 s: the three commands
    /// run side by side, and Docker's copies of Podman's rows are dropped.
    #[cfg(unix)]
    #[test]
    fn list_runs_the_engines_side_by_side() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pluck-test-engines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = |name: &str, text: &str| {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            crate::terminal::shell_quote(&p.to_string_lossy())
        };
        let ps_a = fixture("ps-a.json", PODMAN_PS_A);
        let machines = fixture("machines.json", MACHINES);
        let docker_a = fixture("docker.jsonl", DOCKER_PS_A);
        // Each fake engine says it is up, then waits (up to 10 s) for the
        // other: side by side they meet; one after the other, the first
        // gives up and the listing fails. No timing, so a busy machine
        // cannot fail it.
        let exe = |name: &str, other: &str, body: String| {
            let p = dir.join(name);
            let up = |n: &str| {
                crate::terminal::shell_quote(&dir.join(format!("{n}.up")).to_string_lossy())
            };
            let (me, them) = (up(name), up(other));
            let script = format!(
                "#!/bin/sh\ntouch {me}\ni=0\nwhile [ ! -e {them} ]; do i=$((i+1)); \
                 [ $i -gt 200 ] && exit 3; sleep 0.05; done\n{body}\n"
            );
            std::fs::write(&p, script).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let engines = Engines {
            podman: Some(exe(
                "podman",
                "docker",
                format!("case \"$1\" in ps) cat {ps_a} ;; machine) cat {machines} ;; esac"),
            )),
            docker: Some(exe("docker", "podman", format!("cat {docker_a}"))),
        };
        let (listing, quiet) = list(&engines, true);
        assert_eq!(listing.error, None);
        assert_eq!(quiet, None);
        assert_eq!(listing.machines, ["podman-machine-default"]);
        let names: Vec<&str> = listing.containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.iter().filter(|n| **n == "searxng").count(), 1);
        assert!(names.contains(&"redis-cache"), "Docker's own rows stay");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_listing_keeps_the_last_rows() {
        let mut src = source(podman_only(), false);
        let before = lines(&src.rows(0, ""));
        assert!(!before.is_empty());
        src.apply(Listing {
            containers: Vec::new(),
            machines: Vec::new(),
            error: Some("podman did not answer".into()),
        });
        assert_eq!(lines(&src.rows(0, "")), before, "rows kept");
        assert_eq!(src.error(), Some("podman did not answer"));
        // The next good listing replaces them and clears the error.
        src.apply(Listing::default());
        assert_eq!(src.error(), None);
        assert!(src.rows(0, "").is_empty());
        // Before any listing, a failure is shown as it is.
        src.reset();
        src.apply(Listing {
            error: Some("podman is not running".into()),
            ..Listing::default()
        });
        assert!(src.loaded());
        assert_eq!(src.error(), Some("podman is not running"));
    }
}
