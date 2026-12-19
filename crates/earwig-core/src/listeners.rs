//! Which processes listen on local TCP ports, and what app each one is.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::error::{Error, Result};
use crate::model::{Listener, ProcessInfo};
use crate::platform::{self, ListenSocket, app_facts};

mod app;

pub use app::{AppCategory, AppInfo, AppRuntime, ProcessFacts};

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
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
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
            let started = app_facts::started_ms(l.pid);
            let app = match self.cache.get(&l.pid) {
                Some((s, a)) if s.is_some() && *s == started => a.clone(),
                _ => {
                    let pi = infos.get(&l.pid).cloned().flatten();
                    let cwd = app_facts::cwd(l.pid);
                    let mut a = AppInfo::classify(
                        &ProcessFacts {
                            name: &l.name,
                            command: &l.command,
                            exe: pi.as_ref().and_then(|p| p.path.as_deref()),
                            cwd: cwd.as_deref(),
                            home: self.home.as_deref(),
                        },
                        &|p: &Path| p.exists(),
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
    #[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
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
