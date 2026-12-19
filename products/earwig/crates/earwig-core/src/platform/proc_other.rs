//! Stub of the process details for platforms earwig does not support.

use super::{ProcStatus, RawResources};
use crate::overview::{ProcArgs, ProcBrief, StdStream};

const UNSUPPORTED: &str = "earwig supports macOS only for now";

pub fn proc_args_full(_pid: u32) -> Result<ProcArgs, String> {
    Err(UNSUPPORTED.into())
}

pub fn proc_status(_pid: u32) -> Option<ProcStatus> {
    None
}

pub fn proc_brief(_pid: u32) -> Option<ProcBrief> {
    None
}

pub fn lineage(_pid: u32) -> Vec<ProcBrief> {
    Vec::new()
}

pub fn children(_pid: u32) -> Vec<ProcBrief> {
    Vec::new()
}

pub fn cwd(_pid: u32) -> Result<String, String> {
    Err(UNSUPPORTED.into())
}

pub fn std_streams(_pid: u32) -> [StdStream; 3] {
    let s = StdStream {
        note: Some(UNSUPPORTED.into()),
        ..StdStream::default()
    };
    [s.clone(), s.clone(), s]
}

pub fn resources(_pid: u32) -> Option<RawResources> {
    None
}

pub fn user_name(_uid: u32) -> Option<String> {
    None
}

pub fn my_uid() -> u32 {
    0
}

pub fn signal(_pid: u32, _sig: i32) -> Result<(), String> {
    Err(UNSUPPORTED.into())
}
