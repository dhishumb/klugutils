//! Which processes listen on local TCP ports.

use std::collections::{BTreeMap, HashMap};

use crate::error::{Error, Result};
use crate::model::{Listener, ProcessInfo};
use crate::platform::{self, ListenSocket};

/// Processes listening on local TCP ports, one entry per (pid, port),
/// sorted by port then pid.
///
/// Uses libproc (through netstat2) and falls back to `lsof`. Processes of
/// other users are listed only when the OS lets this user see them.
pub fn list_listeners() -> Result<Vec<Listener>> {
    let sockets = match platform::listen_sockets() {
        Ok(s) => s,
        Err(native) => platform::lsof_listen_sockets()
            .map_err(|lsof| Error::Platform(format!("libproc: {native}; lsof: {lsof}")))?,
    };
    let mut infos: HashMap<u32, Option<ProcessInfo>> = HashMap::new();
    Ok(group(sockets, |pid| {
        infos
            .entry(pid)
            .or_insert_with(|| platform::process_info(pid))
            .clone()
    }))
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
    }
}
