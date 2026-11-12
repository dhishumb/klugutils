//! The Debug tab (3.25.0, plan `docs/plans/pluck-run-debug-http.md`):
//! "since debugger usually requres a terminal and an editor for it to be
//! useful. issei starts debugger but how should editors or debuggers be
//! handled". Shift+Enter on a Run row opens a new tab in the Ply session
//! `debug` (made when missing) with Issei on the right and Kludge on the
//! left, attached to each app's debugger.
//!
//! ```text
//! ply run debug --new --tab --tiling manual --cwd <root>
//!     --title "debug: <name>" --json --
//!     issei launch <slug | --profile p> [--env e]
//!         (--mode debug | --debug-apps a,b) --events <file>
//! ply run debug --split left --size 65% --at <issei pane>
//!     --at-title "debug: <name>" --cwd <root> --title "kludge: <name>"
//!     --json -- kludge debug --set <name> --app <app>=<cwd>:<port>:<adapter>…
//! ```
//!
//! Issei 3.0.0 writes its JSON events to `--events <file>` and shows text
//! in its pane. The file is Pluck's: a new 0600 file in the private
//! `outside` directory (0700), one per debug launch, no secrets in it
//! (Issei's events carry none), removed when the launch ends (`down`, or
//! its pane gone from `ply ls`) or at the next daemon start
//! (`outside::sweep`). A worker thread reads what was appended every
//! `TAIL`, never per frame. From `planned` it learns which apps are
//! debugged (`mode` `debug`, an adapter Kludge takes: debugpy or node);
//! on each `debug_ready` it keeps `{app, cwd, port, adapter}`; once every
//! debugged app has a `debug_ready` or a `debug_fail`, Kludge opens on
//! the left with the ready ones, once (Issei 3.0.0 sends `all_up` only
//! after every `debug_ready`; Kludge does not wait for it). A task that
//! exits before its debugger listens gets `debug_fail` and nothing else:
//! it counts as resolved, not as a failed launch. An lldb app (its port
//! null) is said, "no debugger Kludge can attach", and left out of
//! `--app`. Pluck never connects to a debug port (debugpy takes one
//! client; Issei reads readiness with lsof). Only the fields Issei's
//! contract lists are read; `launch_json` and `config` are not used. The ids Ply gives are
//! read from `ply ls` when needed, never kept (they restart with a cold
//! plyd), and a tab is found by its pane's `name`, `debug: <name>`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::sync::atomic::Ordering;

use serde::Deserialize;

use super::{Built, DebugGo, Done, Item, Nav, Payload, TOOL, Target, parse};
use crate::ply;
use crate::sources::Waker;
use crate::sources::cli::Runner;

/// The first Issei with `--debug-apps`, `--events` and `debug_ready`.
pub const ISSEI_DEBUG: (u32, u32, u32) = (3, 0, 0);
/// The first Kludge with `kludge debug --set`.
pub const KLUDGE_DEBUG: (u32, u32, u32) = (8, 0, 0);
/// The Ply session debug tabs open in.
pub const SESSION: &str = "debug";
/// The left pane's share of the tab (Kludge).
pub const KLUDGE_SIZE: &str = "65%";
/// How often the worker reads what Issei appended.
const TAIL: Duration = Duration::from_millis(150);
/// How often it asks `ply ls` whether the Issei pane is still there.
pub const ALIVE: Duration = Duration::from_secs(5);
/// A debug launch nobody ended (a lost `down`) is let go here.
const LONGEST: Duration = Duration::from_secs(12 * 3600);
/// Kludge's adapters: an app whose `debug_kind` is one of these can be
/// debugged in Kludge; any other (`none`, `lldb`) runs.
pub const ADAPTERS: [&str; 2] = ["debugpy", "node"];

/// The debug tab's title (its Issei pane's `name`).
pub fn tab_title(name: &str) -> String {
    format!("debug: {name}")
}

/// The Kludge pane's title.
pub fn kludge_title(name: &str) -> String {
    format!("kludge: {name}")
}

/// An app's adapter as Kludge takes it, from Issei's `debug_kind`.
pub fn adapter(kind: Option<&str>) -> Option<String> {
    kind.filter(|k| ADAPTERS.contains(k)).map(str::to_string)
}

/// One app of the chooser: its id as `planned.apps[].app` has it (bare in
/// one project, `slug/app` across projects) and its adapter (None: it
/// runs, `run (no debugger)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugApp {
    pub id: String,
    pub adapter: Option<String>,
}

/// The apps debugged: what config `debug_apps` keeps for the row, else
/// every app with an adapter (the first time).
pub fn debugged(apps: &[DebugApp], kept: Option<&Vec<String>>) -> BTreeSet<String> {
    apps.iter()
        .filter(|a| a.adapter.is_some())
        .filter(|a| kept.is_none_or(|k| k.contains(&a.id)))
        .map(|a| a.id.clone())
        .collect()
}

/// What decides the debug flags: every app debugged is `--mode debug`,
/// some are `--debug-apps a,b` (in the apps' order), none is nothing to
/// debug (None).
pub fn debug_flags(apps: &[DebugApp], on: &BTreeSet<String>) -> Option<Vec<String>> {
    let ids: Vec<&str> = apps
        .iter()
        .filter(|a| on.contains(&a.id))
        .map(|a| a.id.as_str())
        .collect();
    if ids.is_empty() {
        return None;
    }
    Some(if ids.len() == apps.len() {
        vec!["--mode".into(), "debug".into()]
    } else {
        vec!["--debug-apps".into(), ids.join(",")]
    })
}

/// A debug launch for the worker.
#[derive(Clone, Debug)]
pub struct Job {
    /// The project's slug or the profile's name (`--set`, the titles).
    pub name: String,
    /// Where the tab opens (the project's root).
    pub cwd: PathBuf,
    /// `issei launch …` (the binary first), `--events` added here.
    pub issei: Vec<String>,
    pub kludge: PathBuf,
    /// Set on `ply` (PATH: the one variable Ply hands on to the pane).
    pub env: Vec<(String, String)>,
    /// The 0600 events file.
    pub events: PathBuf,
}

/// `ply run debug --new --tab --tiling manual …`: the debug tab, Issei in
/// it.
pub fn tab_args(job: &Job) -> Vec<String> {
    let mut a: Vec<String> = [
        "run", SESSION, "--new", "--tab", "--tiling", "manual", "--cwd",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(job.cwd.to_string_lossy().into_owned());
    a.extend(["--title".into(), tab_title(&job.name)]);
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a.extend(job.issei.iter().cloned());
    a.extend(["--events".into(), job.events.to_string_lossy().into_owned()]);
    a
}

/// A name Kludge 8.0 takes for a set or an app: `[a-z0-9_-]` (any case;
/// it names the workspaces `<set>/<app>`), anything else a `-`. Always,
/// not only on a clash: the name keys what Kludge remembers, so Issei's
/// `shop/api` is `shop-api` in every run.
pub fn set_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// What `debug_ready` says of an app (the contract's fields Pluck uses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub app: String,
    pub cwd: String,
    pub port: u16,
    pub adapter: String,
}

impl Ready {
    /// Kludge's `--app <app>=<root>:<port>:<adapter>` (read from the
    /// right, so a root holding `:` is passed as it is).
    pub fn spec(&self) -> String {
        let app = set_name(&self.app);
        format!("{app}={}:{}:{}", self.cwd, self.port, self.adapter)
    }
}

/// `ply run debug --split left --size 65% --at <pane> …`: Kludge left of
/// Issei, attached to the ready apps.
pub fn kludge_args(job: &Job, pane: u64, ready: &[Ready]) -> Vec<String> {
    let mut a: Vec<String> = [
        "run",
        SESSION,
        "--split",
        "left",
        "--size",
        KLUDGE_SIZE,
        "--at",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(pane.to_string());
    a.extend([
        "--at-title".into(),
        tab_title(&job.name),
        "--cwd".into(),
        job.cwd.to_string_lossy().into_owned(),
        "--title".into(),
        kludge_title(&job.name),
    ]);
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a.push(job.kludge.to_string_lossy().into_owned());
    a.extend(["debug".into(), "--set".into(), set_name(&job.name)]);
    for r in ready {
        a.extend(["--app".into(), r.spec()]);
    }
    a
}

/// One event line, as far as Pluck reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The apps debugged (`planned.apps[]` with `mode` `debug` and an
    /// adapter Kludge takes), and those debugged with another (lldb).
    Planned {
        wanted: Vec<String>,
        other: Vec<(String, String)>,
    },
    Ready(Ready),
    /// `debug_fail`: the app and Issei's reason.
    Fail {
        app: String,
        reason: String,
    },
    /// A `debug_ready` without a port: Kludge cannot attach to it.
    NoPort(String),
    /// A `debug_ready` whose adapter Kludge does not take (lldb).
    NoKludge {
        app: String,
        adapter: String,
    },
    /// `fail` (the launch could not go on) with its reason.
    LaunchFail(String),
    /// `down`: the launch is over (`.env` files back).
    Down,
    Other,
}

/// One line of the events file (Issei 3.0.0's contract fields only).
pub fn event(line: &str) -> Option<Event> {
    #[derive(Deserialize)]
    struct PlannedApp {
        app: String,
        #[serde(default)]
        mode: String,
        #[serde(default)]
        adapter: Option<String>,
    }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        apps: Option<Vec<PlannedApp>>,
        #[serde(default)]
        adapter: Option<String>,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    }
    let r: Raw = serde_json::from_str(line.trim()).ok()?;
    Some(match r.kind.as_str() {
        "planned" => {
            let (mut wanted, mut other) = (Vec::new(), Vec::new());
            for a in r.apps.unwrap_or_default() {
                match a.adapter {
                    Some(k) if a.mode == "debug" && ADAPTERS.contains(&k.as_str()) => {
                        wanted.push(a.app)
                    }
                    Some(k) if a.mode == "debug" => other.push((a.app, k)),
                    _ => {}
                }
            }
            Event::Planned { wanted, other }
        }
        "debug_ready" => {
            let app = r.app?;
            let kind = r.adapter.clone().unwrap_or_default();
            if !ADAPTERS.contains(&kind.as_str()) {
                return Some(Event::NoKludge { app, adapter: kind });
            }
            match r.port {
                Some(port) => Event::Ready(Ready {
                    app,
                    cwd: r.cwd.unwrap_or_default(),
                    port,
                    adapter: r.adapter.unwrap_or_default(),
                }),
                None => Event::NoPort(app),
            }
        }
        "debug_fail" => Event::Fail {
            app: r.app.unwrap_or_default(),
            reason: r.reason.unwrap_or_default(),
        },
        "fail" => Event::LaunchFail(match (r.app, r.reason) {
            (Some(a), Some(why)) => format!("{a}: {why}"),
            (None, Some(why)) => why,
            (Some(a), None) => a,
            (None, None) => "failed".into(),
        }),
        "down" => Event::Down,
        _ => Event::Other,
    })
}

/// What the debug launch has heard: the apps to wait for, the ready ones,
/// the failed ones, and whether Kludge went.
#[derive(Debug, Default)]
pub struct Heard {
    /// The apps debugged, in the order planned.
    pub wanted: Option<Vec<String>>,
    pub ready: BTreeMap<String, Ready>,
    pub failed: BTreeMap<String, String>,
    pub kludge: bool,
}

impl Heard {
    /// Take in one event; the footer line it makes, if any.
    pub fn take(&mut self, name: &str, ev: Event) -> Option<String> {
        match ev {
            Event::Planned { wanted, other } => {
                let n = wanted.len();
                self.wanted = Some(wanted);
                let mut said: Vec<String> = other
                    .iter()
                    .map(|(a, k)| format!("{a}: no debugger Kludge can attach ({k})"))
                    .collect();
                if n == 0 {
                    said.push("no app has a debugger Kludge attaches to".into());
                }
                (!said.is_empty()).then(|| format!("{}: {}", tab_title(name), said.join(" · ")))
            }
            Event::NoKludge { app, adapter } => Some(format!(
                "{}: {app}: no debugger Kludge can attach ({adapter})",
                tab_title(name)
            )),
            Event::Ready(r) => {
                let line = format!(
                    "{}: {} ready ({} :{})",
                    tab_title(name),
                    r.app,
                    r.adapter,
                    r.port
                );
                self.ready.insert(r.app.clone(), r);
                Some(line)
            }
            Event::NoPort(app) => {
                self.failed
                    .insert(app.clone(), "its debugger has no port".into());
                Some(format!(
                    "{}: {app}: its debugger has no port",
                    tab_title(name)
                ))
            }
            Event::Fail { app, reason } => {
                let line = format!("{}: {app}: {reason}", tab_title(name));
                self.failed.insert(app, reason);
                Some(line)
            }
            Event::LaunchFail(why) => Some(format!("{}: {why}", tab_title(name))),
            Event::Down | Event::Other => None,
        }
    }

    /// Every app waited for is ready or failed, and Kludge has not gone.
    pub fn settled(&self) -> bool {
        !self.kludge
            && self.wanted.as_ref().is_some_and(|w| {
                !w.is_empty()
                    && w.iter()
                        .all(|a| self.ready.contains_key(a) || self.failed.contains_key(a))
            })
    }

    /// The ready apps Kludge attaches to, in the order they were planned.
    pub fn ready_list(&self) -> Vec<Ready> {
        let Some(w) = &self.wanted else {
            return Vec::new();
        };
        w.iter()
            .filter_map(|a| self.ready.get(a).cloned())
            .collect()
    }
}

/// What the worker tells the source, as it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// The debug tab is open: its Issei pane.
    Started(ply::Started),
    /// Kludge went beside it.
    Kludge(ply::Started),
    /// A footer line.
    Line(String),
}

/// Lines appended to `path` since `at` (whole lines only; `partial`
/// carries the rest to the next read).
fn read_new(path: &Path, at: &mut u64, partial: &mut String) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    if f.seek(SeekFrom::Start(*at)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    *at += buf.len() as u64;
    partial.push_str(&String::from_utf8_lossy(&buf));
    let mut out = Vec::new();
    while let Some(i) = partial.find('\n') {
        let line: String = partial.drain(..=i).collect();
        if !line.trim().is_empty() {
            out.push(line);
        }
    }
    out
}

/// The worker (module docs): opens the tab, tails the events, opens
/// Kludge once, and removes the events file when the launch ends.
/// `alive`: how often `ply ls` is asked whether the Issei pane is there.
/// `said` reports each step. Blocking for the launch's life; its own
/// thread.
pub fn run(ply: &dyn Runner, log: &str, job: &Job, alive: Duration, said: &dyn Fn(Said)) {
    let title = tab_title(&job.name);
    let started = match ply::run_given(ply, log, &tab_args(job), &job.env, "the debug tab") {
        Ok(s) => s,
        Err(e) => {
            crate::outside::remove(&job.events);
            said(Said::Line(format!("{title}: Ply did not open it: {e}")));
            return;
        }
    };
    said(Said::Started(started.clone()));
    let mut heard = Heard::default();
    let (mut at, mut partial) = (0u64, String::new());
    let since = Instant::now();
    let mut asked = Instant::now();
    'tail: loop {
        for line in read_new(&job.events, &mut at, &mut partial) {
            let Some(ev) = event(&line) else { continue };
            let down = ev == Event::Down;
            if let Some(l) = heard.take(&job.name, ev) {
                said(Said::Line(l));
            }
            if heard.settled() {
                heard.kludge = true;
                let ready = heard.ready_list();
                if ready.is_empty() {
                    said(Said::Line(format!(
                        "{title}: no debugger is listening; Kludge not opened"
                    )));
                } else {
                    let args = kludge_args(job, started.pane, &ready);
                    match ply::run_given(ply, log, &args, &job.env, "Kludge beside it") {
                        Ok(k) => said(Said::Kludge(k)),
                        Err(e) => said(Said::Line(format!(
                            "{}: Ply did not open it: {e}",
                            kludge_title(&job.name)
                        ))),
                    }
                }
            }
            if down {
                say!("issei: {title}: the launch is over");
                break 'tail;
            }
        }
        if since.elapsed() > LONGEST {
            break;
        }
        if asked.elapsed() >= alive {
            asked = Instant::now();
            // The Issei pane, by its name in the debug session (its id is
            // read again each time, never kept).
            if let Ok(all) = ply::list(ply, log)
                && ply::named_pane(&all, SESSION, &title).is_none()
            {
                say!("issei: {title}: its tab is gone");
                break;
            }
        }
        std::thread::sleep(TAIL);
    }
    crate::outside::remove(&job.events);
}

/// The debug tab already running for `name` in `ply ls` (its Issei pane).
pub fn running(sessions: &[ply::Session], name: &str) -> Option<u64> {
    ply::named_pane(sessions, SESSION, &tab_title(name))
}

/// A version as asked: None not yet, Some(None) none (no binary, no
/// version line).
pub type Known = Option<Option<(u32, u32, u32)>>;

/// What Shift+Enter says while the versions are being read.
pub const CHECKING: &str = "checking Issei's, Kludge's and Ply's versions; press Shift+Enter again";

/// `x.y.z`.
fn dotted(v: (u32, u32, u32)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// A version's words for what Shift+Enter says: `(this is 2.2.1)`, `(not
/// installed)`.
fn have(v: Option<(u32, u32, u32)>) -> String {
    match v {
        Some(v) => format!("this is {}", dotted(v)),
        None => "not installed".into(),
    }
}

impl super::IsseiSource {
    /// `kludge --version`, asked once per run on a thread.
    pub(super) fn ask_kludge(&self, wake: &Waker) {
        if self.lock_kv().is_some() || self.kludge_asking.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((_, r)) = self.kludge.clone() else {
            *self.lock_kv() = Some(None);
            self.kludge_asking.store(false, Ordering::SeqCst);
            return;
        };
        let (kv, asking, wake) = (
            self.kludge_version.clone(),
            self.kludge_asking.clone(),
            wake.clone(),
        );
        std::thread::spawn(move || {
            let (_, out) = r.run(&["--version".to_string()], ply::TIMEOUT, None);
            let v = out
                .ok()
                .and_then(|o| crate::sources::kludge::parse::version(&o.text));
            match v {
                Some(v) => say!("issei: kludge {}", dotted(v)),
                None => say!("issei: kludge --version: no version line"),
            }
            *kv.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            asking.store(false, Ordering::SeqCst);
            wake();
        });
    }

    fn lock_kv(&self) -> std::sync::MutexGuard<'_, Known> {
        self.kludge_version
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Shift+Enter's gate (Issei 3.0.0, Kludge 8.0.0, Ply 3.5.0): Ok, or
    /// what needs updating (each one named), or `CHECKING`.
    pub(super) fn debug_gate(&self) -> Result<(), String> {
        let issei = match &self.version {
            super::Version::Known(Ok(Some(v)), _) => Some(Some(*v)),
            super::Version::Known(..) => Some(None),
            _ => None,
        };
        let kludge = if self.kludge.is_none() {
            Some(None)
        } else {
            *self.lock_kv()
        };
        let ply = if self.ply.is_none() {
            Some(None)
        } else {
            self.ply_probe.version()
        };
        let (Some(issei), Some(kludge), Some(ply)) = (issei, kludge, ply) else {
            return Err(CHECKING.into());
        };
        let mut need = Vec::new();
        for (what, want, v) in [
            ("Issei", ISSEI_DEBUG, issei),
            ("Kludge", KLUDGE_DEBUG, kludge),
            ("Ply", ply::DEBUG_TABS, ply),
        ] {
            if !v.is_some_and(|v| v >= want) {
                need.push(format!("{what} {} ({})", dotted(want), have(v)));
            }
        }
        if need.is_empty() {
            Ok(())
        } else {
            Err(format!("Debug needs {}", need.join(", ")))
        }
    }

    /// Run row `n`'s apps as the debug chooser lists them: a project's
    /// enabled apps (bare ids), a profile's (`slug/app` when they span
    /// projects), each with its adapter from `list` (`debug_kind`).
    pub(super) fn debug_apps_of(&self, n: usize) -> Vec<DebugApp> {
        let kind = |slug: &str, app: &str| {
            adapter(self.app(slug, app).and_then(|a| a.debug_kind.as_deref()))
        };
        match &self.nodes[n].item {
            Item::RunProject { slug } => self
                .projects
                .iter()
                .find(|p| &p.slug == slug)
                .map(|p| {
                    p.apps
                        .iter()
                        .filter(|a| a.enabled)
                        .map(|a| DebugApp {
                            id: a.id.clone(),
                            adapter: kind(slug, &a.id),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Item::RunProfile { members, .. } => {
                let one = members
                    .iter()
                    .all(|(p, _)| Some(p) == members.first().map(|m| &m.0));
                members
                    .iter()
                    .map(|(p, a)| DebugApp {
                        id: if one { a.clone() } else { format!("{p}/{a}") },
                        adapter: kind(p, a),
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The apps of row `n` debugged now (config `debug_apps`, else each
    /// with an adapter).
    pub(super) fn debug_on(&self, n: usize, apps: &[DebugApp]) -> BTreeSet<String> {
        let kept = super::row_key(&self.nodes[n].item).and_then(|k| self.debug_sel.get(&k));
        debugged(apps, kept)
    }

    /// Whether `id` is a row of the debug chooser.
    pub fn is_debug_app(&self, id: u64) -> bool {
        self.node_of(id)
            .is_some_and(|n| matches!(n.item, Item::DebugApp { .. }))
    }

    /// Space on a chooser row: debug or run (an app with no debugger
    /// always runs), kept in config `debug_apps`. The footer line.
    pub fn toggle_debug(&mut self, id: u64) -> Option<String> {
        let Item::DebugApp { row, app, adapter } = self.node_of(id)?.item.clone() else {
            return None;
        };
        if adapter.is_none() {
            return Some(format!("{app} has no debugger Kludge attaches to: it runs"));
        }
        let apps = self.debug_apps_of(row);
        let mut on = self.debug_on(row, &apps);
        let now = if on.remove(&app) {
            "run"
        } else {
            on.insert(app.clone());
            "debug"
        };
        let key = super::row_key(&self.nodes[row].item)?;
        let list: Vec<String> = apps
            .iter()
            .filter(|a| on.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        self.debug_sel.insert(key.clone(), list.clone());
        crate::config::try_update(|c| {
            c.debug_apps.insert(key, list);
        });
        Some(format!("{app}: {now}"))
    }

    /// A chooser row's tag: `debug`, `run`, `run (no debugger)`.
    pub(super) fn debug_tag(&self, n: usize) -> String {
        let Item::DebugApp { row, app, adapter } = &self.nodes[n].item else {
            return String::new();
        };
        if adapter.is_none() {
            return "run (no debugger)".into();
        }
        let apps = self.debug_apps_of(*row);
        if self.debug_on(*row, &apps).contains(app) {
            "debug".into()
        } else {
            "run".into()
        }
    }

    /// Shift+Enter on Run row `n` (module docs): the gate, prod's second
    /// press, then the chooser (a profile, a project with several apps)
    /// or the debug tab at once (a project with one).
    pub fn debug(&mut self, n: usize, wake: &Waker) -> DebugGo {
        if !self.nodes.get(n).is_some_and(|x| x.item.run_row()) {
            return DebugGo::Wait;
        }
        self.ask_kludge(wake);
        if let Err(why) = self.debug_gate() {
            self.status.push(why);
            return DebugGo::Wait;
        }
        let Some(launch) = self.launch_item(n, false) else {
            return DebugGo::Wait;
        };
        let key = super::row_key(&launch).unwrap_or_default();
        if launch.prod() {
            if !self.armed.confirm(format!("prod {key} debug")) {
                self.status
                    .push("Shift+Enter again debugs on prod · Esc cancels".into());
                return DebugGo::Wait;
            }
        } else {
            self.armed.clear();
        }
        let apps = self.debug_apps_of(n);
        if apps.is_empty() {
            self.status
                .push(format!("{}: no apps to debug", self.nodes[n].text));
            return DebugGo::Wait;
        }
        if matches!(self.nodes[n].item, Item::RunProject { .. }) && apps.len() == 1 {
            if apps[0].adapter.is_none() {
                self.status.push(format!(
                    "{}: no debugger Kludge attaches to (debugpy or node)",
                    apps[0].id
                ));
                return DebugGo::Wait;
            }
            return self.debug_start(n, wake);
        }
        let kids = apps
            .iter()
            .map(|a| {
                Built::leaf(
                    &a.id,
                    a.adapter.as_deref().unwrap_or(""),
                    Item::DebugApp {
                        row: n,
                        app: a.id.clone(),
                        adapter: a.adapter.clone(),
                    },
                )
            })
            .collect();
        let c = self.insert(Built::group(
            &format!("Debug {}", self.nodes[n].text),
            "",
            Item::DebugApps { row: n },
            kids,
        ));
        self.chooser = Some(c);
        DebugGo::Choose
    }

    /// Start row `n`'s debug tab (Enter in the chooser, or at once): the
    /// events file, then the worker (a running tab for it is gone to
    /// instead, never a second one).
    pub fn debug_start(&mut self, n: usize, wake: &Waker) -> DebugGo {
        if let Err(why) = self.debug_gate() {
            self.status.push(why);
            return DebugGo::Wait;
        }
        let (Some(ply), Some((kludge, _))) = (self.ply.clone(), self.kludge.clone()) else {
            return DebugGo::Wait;
        };
        let Some(launch) = self.launch_item(n, false) else {
            return DebugGo::Wait;
        };
        let apps = self.debug_apps_of(n);
        let Some(flags) = debug_flags(&apps, &self.debug_on(n, &apps)) else {
            self.status
                .push("nothing to debug: Space marks an app debug".into());
            return DebugGo::Wait;
        };
        let (name, mut a) = match &launch {
            Item::Launch { slug, env, .. } => (
                slug.clone(),
                ["launch", slug, "--env", env]
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>(),
            ),
            Item::Profile {
                name, env, saved, ..
            } => {
                let mut a: Vec<String> = ["launch", "--profile", name]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                if env != saved {
                    a.extend(["--env".to_string(), env.clone()]);
                }
                (name.clone(), a)
            }
            _ => return DebugGo::Wait,
        };
        a.extend(flags);
        let key = super::row_key(&launch).unwrap_or_default();
        if let Some(p) = self.policy_once.remove(&key)
            && self.at_least(super::POLICY)
        {
            a.extend(["--env-policy".to_string(), p]);
        }
        let mut issei = vec![self.bin.to_string_lossy().into_owned()];
        issei.extend(a);
        let dir = match &self.events_dir {
            Some(d) => crate::outside::private_dir(d),
            None => crate::outside::dir(),
        };
        let events = match dir
            .and_then(|d| crate::outside::write_private(&d, "issei-events", "jsonl", ""))
        {
            Ok(p) => p,
            Err(e) => {
                self.status.push(format!("debug: no events file: {e}"));
                return DebugGo::Wait;
            }
        };
        let launch_node = self.launch_node(launch);
        let (root, _, _) = self.picker_target(launch_node);
        let cwd = root
            .filter(|r| r.is_dir())
            .or_else(|| self.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        // Ply passes on PATH only; the rest goes through `env`.
        let env = vec![("PATH".to_string(), self.launch_path())];
        let issei = ply::with_pane_env(issei, &ply::pane_vars());
        let job = Job {
            name: name.clone(),
            cwd,
            issei,
            kludge,
            env,
            events,
        };
        self.prod_ok = None;
        self.armed.clear();
        let title = tab_title(&name);
        self.status.push(format!("{title}: starting in Ply…"));
        let (tx, epoch, alive, wake) =
            (self.tx.clone(), self.epoch, self.debug_alive, wake.clone());
        std::thread::spawn(move || {
            let send = |payload: Payload| {
                let _ = tx.send(Done {
                    epoch,
                    target: Target::Status,
                    payload,
                });
                wake();
            };
            // A tab of this launch already there: go to it (two would
            // fight over the same ports).
            if let Ok(all) = ply::list(&*ply, TOOL.log)
                && let Some(pane) = running(&all, &name)
            {
                crate::outside::remove(&job.events);
                say!("issei: {title}: running already (pane {pane}); going to it");
                let got = ply::focus(&*ply, TOOL.log, SESSION, pane, &title);
                send(Payload::Focused {
                    session: SESSION.into(),
                    pane,
                    title: title.clone(),
                    got,
                });
                return;
            }
            run(&*ply, TOOL.log, &job, alive, &|said| {
                send(match said {
                    Said::Started(st) => Payload::PlyStarted {
                        title: title.clone(),
                        track: true,
                        got: Ok(ply::Went {
                            started: st,
                            instead: None,
                        }),
                    },
                    Said::Kludge(st) => Payload::Status(format!(
                        "{}: attached, left of Issei (Ply {} · tab {})",
                        kludge_title(&name),
                        st.session,
                        st.tab + 1
                    )),
                    Said::Line(l) => Payload::Status(l),
                })
            });
        });
        DebugGo::Started
    }

    /// Where the panel goes now that an answer is in (once).
    pub fn take_nav(&mut self) -> Option<Nav> {
        self.receive();
        self.nav.take()
    }

    /// `Ctrl+Enter` on a story with Issei 3.0.0: its repo roots from
    /// `story show --json`, then the picker (one) or a chooser (several).
    /// The footer line.
    pub fn branch(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::Story { key, .. } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        if self.kludge.is_none() {
            return Some("Branch in Kludge's Git tab: Kludge is not installed".into());
        }
        let args: Vec<String> = ["story", "show", &key, "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let k = key.clone();
        self.spawn(Target::Status, wake, move |r| Payload::BranchRoots {
            got: super::call(r, &args, super::LIST_TIMEOUT)
                .and_then(|t| super::read(&args, parse::story(&t)))
                .map(|st| {
                    let mut seen = BTreeSet::new();
                    st.repos
                        .into_iter()
                        .filter(|r| !r.root.is_empty() && seen.insert(r.root.clone()))
                        .map(|r| (r.project, r.root))
                        .collect()
                }),
            key: k,
        });
        Some(format!("{key}: reading its repos…"))
    }

    /// `story show`'s roots for `key` (`receive`).
    pub(super) fn branch_roots(&mut self, key: String, got: Result<Vec<(String, String)>, String>) {
        let roots = match got {
            Ok(r) => r,
            Err(e) => {
                self.status.push(e.lines().next().unwrap_or("").to_string());
                return;
            }
        };
        let row = |root: &str, project: &str| {
            let shown = parse::tilde(root, self.home.as_deref());
            Built::leaf(
                &shown,
                &format!("{project}: kludge --tab g, where you pick"),
                Item::Branch {
                    key: key.clone(),
                    root: root.to_string(),
                },
            )
        };
        match roots.as_slice() {
            [] => self.status.push(format!("{key} has no repos to branch in")),
            [(p, r)] => {
                let b = row(r, p);
                let n = self.insert(b);
                self.nav = Some(Nav::Pick(n));
            }
            many => {
                let kids = many.iter().map(|(p, r)| row(r, p)).collect();
                let c = self.insert(Built::group(
                    &format!("Branch {key} in which repo?"),
                    "",
                    Item::BranchRoots { key: key.clone() },
                    kids,
                ));
                self.chooser = Some(c);
                self.nav = Some(Nav::Choose);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kludge 8.0 takes `[a-z0-9_-]` names for sets and apps.
    #[test]
    fn a_set_name_never_holds_a_slash() {
        assert_eq!(set_name("demo-shop"), "demo-shop");
        assert_eq!(set_name("shop/api"), "shop-api");
        assert_eq!(set_name("my shop.v2"), "my-shop-v2");
        let r = Ready {
            app: "shop/api".into(),
            cwd: "/a:b/api".into(),
            port: 5678,
            adapter: "debugpy".into(),
        };
        assert_eq!(r.spec(), "shop-api=/a:b/api:5678:debugpy");
    }

    /// Issei 3.0.0's example: `--debug-apps api --debug-wait`.
    const EVENTS: &str = include_str!("../testdata/issei-3.0-spec-debug-events.jsonl");
    /// Two apps debugged, web's root holding ':'.
    const EVENTS_TWO: &str = include_str!("../testdata/issei-3.0-spec-debug-events-two.jsonl");

    fn job() -> Job {
        Job {
            name: "demo-shop".into(),
            cwd: PathBuf::from("/Users/me/src/demo-shop"),
            issei: vec![
                "/x/issei".into(),
                "launch".into(),
                "demo-shop".into(),
                "--env".into(),
                "local".into(),
                "--mode".into(),
                "debug".into(),
            ],
            kludge: PathBuf::from("/x/kludge"),
            env: Vec::new(),
            events: PathBuf::from("/tmp/pluck-edit-501/issei-events-ab12.jsonl"),
        }
    }

    /// Kludge's `--app`s once settled, how many times it settled, and the
    /// lines said, for `events`.
    fn heard(events: &str) -> (Vec<String>, usize, Vec<String>) {
        let mut h = Heard::default();
        let mut lines = Vec::new();
        let mut opened = 0;
        let mut specs = Vec::new();
        for l in events.lines() {
            if let Some(ev) = event(l) {
                lines.extend(h.take("demo-shop", ev));
                if h.settled() {
                    h.kludge = true;
                    opened += 1;
                    specs = h.ready_list().iter().map(Ready::spec).collect();
                }
            }
        }
        (specs, opened, lines)
    }

    #[test]
    fn issei_3s_example_stream_opens_kludge_once_on_debug_ready() {
        let (specs, opened, lines) = heard(EVENTS);
        assert_eq!(opened, 1);
        assert_eq!(
            specs,
            ["api=/Users/me/src/demo-shop/api:5678:debugpy"],
            "worker runs: not waited for, not attached"
        );
        assert_eq!(lines, ["debug: demo-shop: api ready (debugpy :5678)"]);
        // Kludge goes on debug_ready, before `up` and `all_up`.
        let at = EVENTS
            .lines()
            .position(|l| l.contains("\"debug_ready\""))
            .unwrap();
        let mut h = Heard::default();
        for l in EVENTS.lines().take(at + 1) {
            if let Some(ev) = event(l) {
                h.take("x", ev);
            }
        }
        assert!(h.settled());
    }

    #[test]
    fn an_lldb_app_is_said_and_left_out_and_a_finished_task_is_resolved() {
        let (specs, opened, lines) = heard(
            r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"cli","mode":"debug","adapter":"lldb"},{"app":"migrate","mode":"debug","adapter":"debugpy"}]}
{"type":"debug_ready","app":"cli","adapter":"lldb","port":null,"pid":7,"root":"/r","cwd":"/r/cli","launch_json":null,"config":"issei: cli (local)"}
{"type":"done","app":"migrate"}
{"type":"debug_fail","app":"migrate","adapter":"debugpy","port":5679,"reason":"finished before its debugger was seen listening"}
{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":8,"root":"/r","cwd":"/r/api","launch_json":null,"config":"issei: api (local)"}"#,
        );
        assert_eq!(opened, 1);
        assert_eq!(specs, ["api=/r/api:5678:debugpy"]);
        assert_eq!(
            lines[..3],
            [
                "debug: demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug: demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug: demo-shop: migrate: finished before its debugger was seen listening",
            ]
        );
    }

    #[test]
    fn the_events_wait_for_every_debugged_app_then_open_kludge_once() {
        let mut h = Heard::default();
        let mut lines = Vec::new();
        let mut opened = 0;
        for l in EVENTS_TWO.lines() {
            if let Some(ev) = event(l) {
                lines.extend(h.take("demo-shop", ev));
                if h.settled() {
                    h.kludge = true;
                    opened += 1;
                }
            }
        }
        assert_eq!(opened, 1, "Kludge once, on the second debug_ready");
        assert_eq!(
            h.ready_list().iter().map(Ready::spec).collect::<Vec<_>>(),
            [
                "api=/Users/me/src/demo-shop/api:5678:debugpy",
                "web=/Users/me/src/demo:shop/web:9229:node",
            ],
            "a root holding ':' passes through untouched"
        );
        assert_eq!(lines[0], "debug: demo-shop: api ready (debugpy :5678)");
    }

    #[test]
    fn the_argv_of_the_tab_and_of_kludge_beside_it() {
        let j = job();
        let a = tab_args(&j);
        assert_eq!(
            a[..10],
            [
                "run",
                "debug",
                "--new",
                "--tab",
                "--tiling",
                "manual",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "debug: demo-shop"
            ]
        );
        let tail = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            a[tail + 1..],
            [
                "/x/issei",
                "launch",
                "demo-shop",
                "--env",
                "local",
                "--mode",
                "debug",
                "--events",
                "/tmp/pluck-edit-501/issei-events-ab12.jsonl"
            ]
        );
        let r = Ready {
            app: "web".into(),
            cwd: "/a:b/web".into(),
            port: 9229,
            adapter: "node".into(),
        };
        let k = kludge_args(&j, 7, &[r]);
        let tail = k.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            k[..tail - 1],
            [
                "run",
                "debug",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "7",
                "--at-title",
                "debug: demo-shop",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "kludge: demo-shop"
            ]
        );
        assert_eq!(
            k[tail + 1..],
            [
                "/x/kludge",
                "debug",
                "--set",
                "demo-shop",
                "--app",
                "web=/a:b/web:9229:node"
            ]
        );
    }

    #[test]
    fn all_debugged_is_mode_debug_some_is_debug_apps_none_is_nothing() {
        let apps = vec![
            DebugApp {
                id: "api".into(),
                adapter: Some("debugpy".into()),
            },
            DebugApp {
                id: "worker".into(),
                adapter: None,
            },
            DebugApp {
                id: "web".into(),
                adapter: Some("node".into()),
            },
        ];
        // The first time: every app with an adapter.
        let on = debugged(&apps, None);
        assert_eq!(on, BTreeSet::from(["api".to_string(), "web".to_string()]));
        assert_eq!(
            debug_flags(&apps, &on),
            Some(vec!["--debug-apps".to_string(), "api,web".to_string()])
        );
        let kept = vec!["web".to_string()];
        assert_eq!(
            debug_flags(&apps, &debugged(&apps, Some(&kept))),
            Some(vec!["--debug-apps".to_string(), "web".to_string()])
        );
        assert_eq!(debug_flags(&apps, &BTreeSet::new()), None);
        let both = &apps[..1];
        assert_eq!(
            debug_flags(both, &debugged(both, None)),
            Some(vec!["--mode".to_string(), "debug".to_string()])
        );
        assert_eq!(adapter(Some("lldb")), None);
        assert_eq!(adapter(Some("node")).as_deref(), Some("node"));
    }

    #[test]
    fn a_debug_fail_is_said_and_kludge_opens_with_the_others() {
        let mut h = Heard::default();
        let lines = [
            r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"web","mode":"debug","adapter":"node"},{"app":"worker","mode":"run","adapter":null}]}"#,
            r#"{"type":"debug_fail","app":"web","adapter":"node","port":9229,"reason":"port 9229 in use"}"#,
            r#"{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":41,"root":"/r","cwd":"/r/api","launch_json":"/r/.vscode/launch.json","config":"issei: api"}"#,
        ];
        let mut said = Vec::new();
        for l in lines {
            said.extend(h.take("shop", event(l).unwrap()));
        }
        assert!(h.settled());
        assert_eq!(said[0], "debug: shop: web: port 9229 in use");
        assert_eq!(
            h.ready_list().iter().map(Ready::spec).collect::<Vec<_>>(),
            ["api=/r/api:5678:debugpy"]
        );
    }

    #[test]
    fn the_running_tab_is_found_by_its_panes_name_in_the_debug_session() {
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(running(&all, "demo-shop"), Some(12));
        assert_eq!(
            running(&all, "other"),
            None,
            "a title, not a name, is not it"
        );
    }
}
