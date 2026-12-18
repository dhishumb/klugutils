//! Processes for a scenario: which ones name a scratch folder, whether a
//! pid or a process group still runs, signals. macOS reads `ps`; Linux
//! reads `/proc` (no `pgrep` / `procps` needed, so a bare container
//! works).

use std::path::Path;
use std::time::Duration;

/// `pid` exists (a zombie counts until it is reaped).
pub fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Some process of group `pgid` exists.
pub fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 to a group only checks that a member exists.
    let r = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The process group `pid` is in, while it runs.
pub fn pgid_of(pid: u32) -> Option<u32> {
    // SAFETY: getpgid only reads the kernel's table.
    let g = unsafe { libc::getpgid(pid as libc::pid_t) };
    (g > 0).then_some(g as u32)
}

/// Send `sig` to `pid`. Only for a process the scenario started, or one
/// [`pids_naming`] found under its scratch folder.
pub fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: a plain kill(2) on a pid the caller owns.
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// Send `sig` to every process of group `pgid`.
pub fn signal_group(pgid: u32, sig: libc::c_int) {
    // SAFETY: a plain killpg on a group the caller started.
    unsafe {
        libc::kill(-(pgid as libc::pid_t), sig);
    }
}

/// Poll every 20 ms until `pid` is gone; false at `timeout`.
pub fn gone_within(pid: u32, timeout: Duration) -> bool {
    crate::poll_until(timeout, || !alive(pid))
}

/// Poll every 20 ms until group `pgid` has no process; false at `timeout`.
pub fn group_gone_within(pgid: u32, timeout: Duration) -> bool {
    crate::poll_until(timeout, || !group_alive(pgid))
}

/// Every process's (pid, parent pid, command line), this one included.
pub fn table() -> Vec<(u32, u32, String)> {
    imp::table()
}

/// The command line of `pid` (for a leftover report).
pub fn command_of(pid: u32) -> String {
    table()
        .into_iter()
        .find(|(p, _, _)| *p == pid)
        .map(|(_, _, c)| c)
        .unwrap_or_default()
}

/// The children of `pid` (one level).
pub fn children_of(pid: u32) -> Vec<u32> {
    table()
        .into_iter()
        .filter(|(_, pp, _)| *pp == pid)
        .map(|(p, _, _)| p)
        .collect()
}

/// Every process under `pids` (children, their children, ...), `pids`
/// themselves left out.
pub fn descendants(pids: &[u32]) -> Vec<u32> {
    let table = table();
    let mut found: Vec<u32> = Vec::new();
    let mut frontier: Vec<u32> = pids.to_vec();
    while !frontier.is_empty() {
        let next: Vec<u32> = table
            .iter()
            .filter(|(p, pp, _)| frontier.contains(pp) && !found.contains(p) && !pids.contains(p))
            .map(|(p, _, _)| *p)
            .collect();
        found.extend(&next);
        frontier = next;
    }
    found
}

/// Processes whose command line names a path inside `dir`, this test
/// process left out. The pattern ends in `/`: `ksc-7-1` alone would also
/// match `ksc-7-10`, another scenario's folder, and kill its processes.
pub fn pids_naming(dir: &Path) -> Vec<u32> {
    let pattern = format!("{}/", dir.display());
    let me = std::process::id();
    table()
        .into_iter()
        .filter(|(p, _, c)| *p != me && c.contains(&pattern) && !c.contains("<defunct>"))
        .map(|(p, _, _)| p)
        .collect()
}

#[cfg(target_os = "linux")]
mod imp {
    pub fn table() -> Vec<(u32, u32, String)> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(raw) = std::fs::read(e.path().join("cmdline")) else {
                continue;
            };
            // A zombie has an empty cmdline: nothing names a folder.
            let cmd = raw
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            // stat: `pid (comm) state ppid ...`; comm may hold spaces or
            // parentheses, so read after the last `)`.
            let ppid = std::fs::read_to_string(e.path().join("stat"))
                .ok()
                .and_then(|s| {
                    let rest = &s[s.rfind(')')? + 1..];
                    rest.split_whitespace().nth(1)?.parse().ok()
                })
                .unwrap_or(0);
            out.push((pid, ppid, cmd));
        }
        out
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn table() -> Vec<(u32, u32, String)> {
        let Ok(out) = std::process::Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=,ppid=,command="])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let l = l.trim_start();
                let (pid, rest) = l.split_once(char::is_whitespace)?;
                let rest = rest.trim_start();
                let (ppid, cmd) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                Some((
                    pid.parse().ok()?,
                    ppid.parse().ok()?,
                    cmd.trim().to_string(),
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Folder `...-1` never claims a process of folder `...-10` (a
    /// parallel run's stop killed another scenario's fake Issei that way).
    #[test]
    fn a_folder_finds_only_its_own_processes() {
        let base = std::env::temp_dir().join(format!("kscn-self-{}", std::process::id()));
        let (one, ten) = (base.join("h-1"), base.join("h-10"));
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 30; :", "sh"])
            .arg(ten.join("bin/issei"))
            .spawn()
            .expect("spawn sh");
        let pid = child.id();
        assert!(
            crate::poll_until(Duration::from_secs(5), || pids_naming(&ten).contains(&pid)),
            "the table never named {pid}"
        );
        assert!(!pids_naming(&one).contains(&pid));
        assert!(alive(pid));
        assert!(children_of(std::process::id()).contains(&pid));
        let _ = child.kill();
        let _ = child.wait();
        assert!(!alive(pid));
    }

    /// A group is alive while any member runs, and gone after its leader
    /// and its children are.
    #[test]
    fn a_process_group_is_seen_until_its_last_member_ends() {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 30 & wait"])
            .process_group(0)
            .spawn()
            .expect("spawn sh");
        let pgid = child.id();
        assert_eq!(pgid_of(pgid), Some(pgid));
        assert!(group_alive(pgid));
        signal_group(pgid, libc::SIGKILL);
        let _ = child.wait();
        assert!(group_gone_within(pgid, Duration::from_secs(5)));
    }
}
