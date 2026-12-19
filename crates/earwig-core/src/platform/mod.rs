//! Operating-system access. Everything that calls into libproc, sysctl or
//! runs a system tool lives under here; the rest of the crate sees plain
//! data.
//!
//! macOS is the supported platform. Other platforms compile against a stub
//! that reports nothing, so the SDK's types and parsers stay usable.

use std::net::IpAddr;

use crate::parse::NettopSocket;

pub const NETTOP: &str = "/usr/bin/nettop";
pub const LOG: &str = "/usr/bin/log";
pub const LSOF: &str = "/usr/sbin/lsof";

/// A TCP socket in LISTEN state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenSocket {
    pub pid: u32,
    pub addr: IpAddr,
    pub port: u16,
}

/// A regular file a process has open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenFile {
    pub pid: u32,
    pub path: String,
    pub writable: bool,
}

/// Whether the BPF devices packet capture needs can be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BpfProbe {
    /// This device opened for reading.
    Readable(String),
    /// Every device is in use by other captures, but none refused access.
    Busy,
    /// The devices exist and this user may not open them.
    Denied,
    /// No `/dev/bpf*` devices.
    NoDevices,
    /// Not a platform with BPF devices.
    Unsupported,
}

/// Sockets of some processes, as observed by one poll.
pub type Sockets = Vec<NettopSocket>;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(not(target_os = "macos"))]
mod other;
#[cfg(not(target_os = "macos"))]
pub use other::*;
