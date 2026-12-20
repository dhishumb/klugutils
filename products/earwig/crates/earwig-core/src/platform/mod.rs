//! Operating-system access. Everything that calls into libproc, sysctl or
//! runs a system tool lives under here; the rest of the crate sees plain
//! data.
//!
//! macOS (`macos.rs`, `proc_macos.rs`) and Linux (`linux.rs`,
//! `proc_linux.rs`, reading `/proc` through the pure readers in
//! [`procfs`]) are real. Other platforms compile against a stub that
//! reports nothing, so the SDK's types and parsers stay usable.

use std::io::Read;
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::parse::NettopSocket;

pub const NETTOP: &str = "/usr/bin/nettop";
/// Whether this platform has `nettop` (per-socket byte counts). Linux
/// has no counterpart: its sockets come from `/proc`, without bytes.
pub const HAS_NETTOP: bool = cfg!(target_os = "macos");
pub const LOG: &str = "/usr/bin/log";
pub const LSOF: &str = "/usr/sbin/lsof";
/// Stack sampler (profiling).
pub const SAMPLE: &str = "/usr/bin/sample";
/// Memory regions and malloc zones.
pub const VMMAP: &str = "/usr/bin/vmmap";
/// Live malloc blocks by type and size.
pub const HEAP: &str = "/usr/bin/heap";
/// Unreachable malloc blocks.
pub const LEAKS: &str = "/usr/bin/leaks";
/// Allocation stacks (needs MallocStackLogging in the target).
pub const MALLOC_HISTORY: &str = "/usr/bin/malloc_history";

/// Lets a running tool (`sample`, `heap`, ...) be stopped from another
/// thread: [`ToolGuard::cancel`] kills whatever runs under the guard now
/// and makes later runs fail at once. A session cancels its guards when it
/// stops, so no helper outlives it.
#[derive(Debug, Default)]
pub struct ToolGuard {
    cancelled: AtomicBool,
    /// Pids of running tools. A pid is removed (under this lock) only when
    /// its process has been reaped, so `cancel` never signals a reused pid.
    pids: Mutex<Vec<u32>>,
}

impl ToolGuard {
    pub fn new() -> ToolGuard {
        ToolGuard::default()
    }

    /// Kill running tools and refuse new ones.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let pids = self.pids.lock().unwrap_or_else(|e| e.into_inner());
        for pid in pids.iter() {
            // SAFETY: plain syscall; the pid is our unreaped child.
            unsafe {
                libc::kill(*pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Number of tools running now.
    pub fn running(&self) -> usize {
        self.pids.lock().map(|p| p.len()).unwrap_or(0)
    }
}

/// What a tool printed.
#[derive(Clone, Debug, Default)]
pub struct ToolOutput {
    pub stdout: String,
    pub stderr: String,
    /// Exit code; `None` when killed by a signal.
    pub code: Option<i32>,
}

/// Run a tool to completion and capture its output. It is killed when
/// `guard` is cancelled or after `timeout`, and an error is returned.
pub fn run_tool(
    cmd: &mut Command,
    timeout: Duration,
    guard: &ToolGuard,
) -> Result<ToolOutput, String> {
    if guard.is_cancelled() {
        return Err("cancelled".into());
    }
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    let pid = child.id();
    guard
        .pids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(pid);
    if guard.is_cancelled() {
        let _ = child.kill();
    }
    // Read both pipes on threads so a chatty tool cannot block on a full
    // pipe while we wait for it.
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        {
            let mut pids = guard.pids.lock().unwrap_or_else(|e| e.into_inner());
            match child.try_wait() {
                Ok(Some(st)) => {
                    pids.retain(|p| *p != pid);
                    break Some(st);
                }
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        timed_out = true;
                        let _ = child.kill();
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let st = child.wait().ok();
                    pids.retain(|p| *p != pid);
                    break st;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if guard.is_cancelled() {
        return Err("cancelled".into());
    }
    if timed_out {
        return Err(format!("{name} took longer than {}s", timeout.as_secs()));
    }
    Ok(ToolOutput {
        stdout,
        stderr,
        code: status.and_then(|s| s.code()),
    })
}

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

/// Whether packet capture can open what it needs: on macOS the BPF
/// devices; on Linux a raw packet socket, here or through the capture
/// helper (`install::HELPER`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BpfProbe {
    /// This device opened for reading (Linux: how capture runs, the
    /// helper's path or this process itself).
    Readable(String),
    /// Every device is in use by other captures, but none refused access.
    Busy,
    /// The devices exist and this user may not open them (Linux: no
    /// raw-socket capability here and no usable capture helper).
    Denied,
    /// No `/dev/bpf*` devices.
    NoDevices,
    /// Not a platform with BPF devices.
    Unsupported,
}

/// Sockets of some processes, as observed by one poll.
pub type Sockets = Vec<NettopSocket>;

pub mod procfs;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod other;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use other::*;

// Process details for the Overview tab, `earwig info` and restart.
#[cfg(target_os = "macos")]
mod proc_macos;
#[cfg(target_os = "macos")]
pub use proc_macos::*;
#[cfg(target_os = "linux")]
mod proc_linux;
#[cfg(target_os = "linux")]
pub use proc_linux::*;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod proc_other;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use proc_other::*;

/// Resource figures of one process at one moment (see
/// [`resources`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawResources {
    /// User + system CPU time, nanoseconds.
    pub cpu_ns: u64,
    pub resident_bytes: Option<u64>,
    pub footprint_bytes: Option<u64>,
    pub threads: Option<u32>,
    pub open_files: Option<u32>,
    pub sockets: Option<u32>,
}

/// Owner, state and job of a process (see [`proc_status`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcStatus {
    pub uid: u32,
    pub ppid: u32,
    pub pgid: u32,
    /// Controlling terminal device (0: none).
    pub tty_dev: u32,
    /// `running`, `sleeping`, `stopped`, `zombie`, `idle`.
    pub state: String,
    pub started_ms: u64,
    pub name: String,
}
