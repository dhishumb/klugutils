//! Which processes listen on local TCP ports, and what app each one is.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::error::{Error, Result};
use crate::model::{Listener, ProcessInfo};
use crate::platform::{self, ListenSocket};

mod app;

pub use app::{AppCategory, AppInfo, AppRuntime, ProcessFacts, ProjectNaming};
pub(crate) use app::{markers_at, nearest_marked, runtime_of};

/// The user's home folder (projects are looked for under it).
pub(crate) fn home_dir() -> Option<String> {
    std::env::var("HOME").ok().filter(|h| !h.is_empty())
}

/// What the live process `pid` is: the one place both the listener list
/// and the Overview ([`crate::inspect`]) learn a process's project and
/// runtime, so they always agree. `name`, `command` and `exe` are its
/// [`ProcessInfo`]'s; the working directory is read here, and a compiled
/// program's executable is probed only when its name and place do not
/// tell ([`AppInfo::classify_with`]).
pub(crate) fn app_info_of(
    pid: u32,
    name: &str,
    command: &str,
    exe: Option<&str>,
    home: Option<&str>,
) -> AppInfo {
    let cwd = platform::cwd(pid).ok();
    let mut a = AppInfo::classify_with(
        &ProcessFacts {
            name,
            command,
            exe,
            cwd: cwd.as_deref(),
            home,
        },
        &|p: &Path| p.exists(),
        &|exe: &Path| Some(crate::inspect::probe_binary(exe).0),
    );
    a.started_ms = platform::proc_status(pid).map(|s| s.started_ms);
    a.package = a
        .project_root
        .as_deref()
        .and_then(|r| crate::overview::manifest_name_for(Path::new(r), exe.map(Path::new)));
    a
}

/// Processes listening on local TCP ports, one entry per (pid, port),
/// sorted by port then pid, each with its [`AppInfo`] (project, runtime,
/// category).
///
/// Uses libproc (through netstat2) and falls back to `lsof`. Processes of
/// other users are listed only when the OS lets this user see them. To
/// list repeatedly, keep a [`ListenerScanner`]: it remembers each
/// process's [`AppInfo`].
pub fn list_listeners() -> Result<Vec<Listener>> {
    ListenerScanner::new().scan()
}

/// Lists listeners again and again, working out each process's
/// [`AppInfo`] once: it is cached by (pid, start time), so a pid reused by
/// a new process is looked at afresh. Meant for a background thread (the
/// first scan reads a few files per process; later ones only what is new).
#[derive(Debug, Default)]
pub struct ListenerScanner {
    cache: HashMap<u32, (Option<u64>, AppInfo)>,
    home: Option<String>,
}

impl ListenerScanner {
    /// Projects are looked for under `$HOME`.
    pub fn new() -> ListenerScanner {
        ListenerScanner {
            cache: HashMap::new(),
            home: home_dir(),
        }
    }

    /// The listeners now (see [`list_listeners`]).
    pub fn scan(&mut self) -> Result<Vec<Listener>> {
        let sockets = match platform::listen_sockets() {
            Ok(s) => s,
            Err(native) => platform::lsof_listen_sockets()
                .map_err(|lsof| Error::Platform(format!("libproc: {native}; lsof: {lsof}")))?,
        };
        let mut infos: HashMap<u32, Option<ProcessInfo>> = HashMap::new();
        let mut listeners = group(sockets, |pid| {
            infos
                .entry(pid)
                .or_insert_with(|| platform::process_info(pid))
                .clone()
        });
        let mut apps: HashMap<u32, AppInfo> = HashMap::new();
        for l in &listeners {
            if apps.contains_key(&l.pid) {
                continue;
            }
            let started = platform::proc_status(l.pid).map(|s| s.started_ms);
            let app = match self.cache.get(&l.pid) {
                Some((s, a)) if s.is_some() && *s == started => a.clone(),
                _ => {
                    let pi = infos.get(&l.pid).cloned().flatten();
                    let mut a = app_info_of(
                        l.pid,
                        &l.name,
                        &l.command,
                        pi.as_ref().and_then(|p| p.path.as_deref()),
                        self.home.as_deref(),
                    );
                    a.started_ms = started;
                    self.cache.insert(l.pid, (started, a.clone()));
                    a
                }
            };
            apps.insert(l.pid, app);
        }
        self.cache.retain(|pid, _| apps.contains_key(pid));
        for l in &mut listeners {
            l.app = apps.get(&l.pid).cloned();
        }
        Ok(listeners)
    }
}

/// Merge sockets into one [`Listener`] per (pid, port).
pub(crate) fn group(
    sockets: Vec<ListenSocket>,
    mut info: impl FnMut(u32) -> Option<ProcessInfo>,
) -> Vec<Listener> {
    let mut by_key: BTreeMap<(u16, u32), Listener> = BTreeMap::new();
    for s in sockets {
        let entry = by_key.entry((s.port, s.pid)).or_insert_with(|| {
            let pi = info(s.pid);
            Listener {
                port: s.port,
                pid: s.pid,
                name: pi
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| format!("pid {}", s.pid)),
                command: pi.map(|p| p.command).unwrap_or_default(),
                addresses: Vec::new(),
                app: None,
            }
        });
        if !entry.addresses.contains(&s.addr) {
            entry.addresses.push(s.addr);
        }
    }
    by_key.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{lsof_listeners, parse_lsof};

    #[test]
    fn groups_lsof_fixture_by_pid_and_port() {
        let procs = parse_lsof(include_str!("../tests/fixtures/lsof_listen.txt"));
        let sockets = lsof_listeners(&procs)
            .into_iter()
            .map(|l| ListenSocket {
                pid: l.pid,
                addr: l.addr,
                port: l.port,
            })
            .collect();
        let got = group(sockets, |pid| {
            Some(ProcessInfo {
                pid,
                name: format!("n{pid}"),
                command: format!("cmd {pid}"),
                path: None,
            })
        });
        let summary: Vec<(u16, u32, usize, &str)> = got
            .iter()
            .map(|l| (l.port, l.pid, l.addresses.len(), l.command.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (3000, 5151, 2, "cmd 5151"),
                (5432, 6262, 1, "cmd 6262"),
                (8000, 4242, 2, "cmd 4242"),
            ]
        );
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn sees_own_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let all = list_listeners().unwrap();
        let me = all
            .iter()
            .find(|x| x.port == port)
            .expect("own listener listed");
        assert_eq!(me.pid, std::process::id());
        assert!(!me.name.is_empty());
        // Enriched: this test binary runs from the workspace's target/.
        let app = me.app.as_ref().expect("app info");
        assert!(app.started_ms.is_some() && app.exe.is_some());
        assert!(app.cwd.is_some());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn scanner_caches_by_pid_and_start_time() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut s = ListenerScanner::new();
        let first = s.scan().unwrap();
        let me = first.iter().find(|x| x.port == port).unwrap().clone();
        assert!(s.cache.contains_key(&me.pid));
        // Poison the cached entry: a second scan reuses it (same start).
        s.cache.get_mut(&me.pid).unwrap().1.title = "cached".into();
        let second = s.scan().unwrap();
        let again = second.iter().find(|x| x.port == port).unwrap();
        assert_eq!(again.app.as_ref().unwrap().title, "cached");
        // A different start time (a reused pid) is looked at afresh.
        s.cache.get_mut(&me.pid).unwrap().0 = Some(1);
        let third = s.scan().unwrap();
        let fresh = third.iter().find(|x| x.port == port).unwrap();
        assert_ne!(fresh.app.as_ref().unwrap().title, "cached");
    }
}
