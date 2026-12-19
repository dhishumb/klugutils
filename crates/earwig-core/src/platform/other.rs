//! Stub for platforms earwig does not support yet: everything reports
//! "unsupported" so callers fall back or show an empty list.

use super::{ListenSocket, OpenFile, Sockets};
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
