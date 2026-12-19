//! Stub for platforms earwig does not support yet: everything reports
//! "unsupported" so callers fall back or show an empty list.

use super::{BpfProbe, ListenSocket, OpenFile, Sockets};
use crate::model::ProcessInfo;

const UNSUPPORTED: &str = "earwig supports macOS only for now";

pub fn process_info(pid: u32) -> Option<ProcessInfo> {
    Some(ProcessInfo {
        pid,
        name: format!("pid {pid}"),
        command: String::new(),
        path: None,
    })
}

pub fn is_alive(_pid: u32) -> bool {
    false
}

pub fn descendants(_pid: u32) -> Vec<u32> {
    Vec::new()
}

pub fn listen_sockets() -> Result<Vec<ListenSocket>, String> {
    Err(UNSUPPORTED.into())
}

pub fn lsof_listen_sockets() -> Result<Vec<ListenSocket>, String> {
    Err(UNSUPPORTED.into())
}

pub fn open_files(_pids: &[u32]) -> Result<Vec<OpenFile>, String> {
    Err(UNSUPPORTED.into())
}

pub fn lsof_open_files(_pids: &[u32]) -> Result<Vec<OpenFile>, String> {
    Err(UNSUPPORTED.into())
}

pub fn nettop_sockets(_pids: &[u32]) -> Result<Sockets, String> {
    Err(UNSUPPORTED.into())
}

pub fn netstat_sockets(_pids: &[u32]) -> Result<Sockets, String> {
    Err(UNSUPPORTED.into())
}

pub fn pid_sockets(_pids: &[u32]) -> Result<Sockets, String> {
    Err(UNSUPPORTED.into())
}

pub fn tcp_socket_owner(
    _local: std::net::SocketAddr,
    _remote: std::net::SocketAddr,
) -> Option<u32> {
    None
}

pub fn local_addrs() -> Vec<std::net::IpAddr> {
    Vec::new()
}

pub fn default_interface() -> Option<String> {
    None
}

pub fn bpf_probe() -> BpfProbe {
    BpfProbe::Unsupported
}

pub fn current_user() -> Option<String> {
    std::env::var("USER").ok()
}

pub fn install_facts(user: Option<&str>) -> crate::install::InstallFacts {
    crate::install::InstallFacts {
        user: user
            .map(str::to_string)
            .or_else(current_user)
            .unwrap_or_default(),
        ..Default::default()
    }
}

pub fn sample_report(
    _pid: u32,
    _secs: u32,
    _interval_ms: u32,
    _guard: &super::ToolGuard,
) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub fn vmmap_summary(_pid: u32, _guard: &super::ToolGuard) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub fn heap_report(_pid: u32, _guard: &super::ToolGuard) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub fn leaks_report(_pid: u32, _guard: &super::ToolGuard) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub fn malloc_history_tree(_pid: u32, _guard: &super::ToolGuard) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}
