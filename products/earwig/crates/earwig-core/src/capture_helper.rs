//! Linux packet capture through earwig's capture helper.
//!
//! On Linux, capture needs the raw-socket capability. `earwig install`
//! copies earwig to [`crate::install::HELPER`] with that one file
//! capability (see [`crate::install`]). Started from that path, the
//! binary is the helper and nothing else ([`is_helper_exe`],
//! [`helper_main`]): it opens one interface with libpcap (never
//! promiscuous), drops every capability, and writes the packets to its
//! standard output in the format below, until its reader goes away.
//! earwig starts one helper per interface and reads them
//! (`session/capture.rs`).
//!
//! The stream, version [`crate::install::HELPER_VERSION`]: one header
//! line, `earwig-capture <version> <link type>\n` (the libpcap DLT
//! number), then frames: the capture time in ms since the epoch (u64,
//! little-endian), the frame's length (u32, little-endian, at most
//! [`MAX_FRAME`]) and its bytes. A failure is one line on standard
//! error and a non-zero exit.
//!
//! The framing is pure and tested on every platform; the helper itself
//! is Linux with the `pcap` feature only.

use crate::install::HELPER_VERSION;

/// The header's first word.
pub const MAGIC: &str = "earwig-capture";

/// The largest frame the stream carries (snaplen is 65 535).
pub const MAX_FRAME: usize = 262_144;

/// The header line for a capture with this link type.
pub fn header_line(dlt: i32) -> String {
    format!("{MAGIC} {HELPER_VERSION} {dlt}\n")
}

/// The link type in a header line; `Err` says why it is not one this
/// earwig reads.
pub fn parse_header(line: &str) -> Result<i32, String> {
    let mut w = line.trim_end_matches('\n').split(' ');
    match (w.next(), w.next(), w.next(), w.next()) {
        (Some(MAGIC), Some(v), Some(dlt), None) => {
            if v != HELPER_VERSION.to_string() {
                return Err(format!(
                    "the capture helper speaks version {v}, this earwig {HELPER_VERSION}: run `earwig install` again"
                ));
            }
            dlt.parse()
                .map_err(|_| format!("the capture helper named no link type ({dlt:?})"))
        }
        _ => Err("the capture helper's first line is not earwig's".into()),
    }
}

/// Append one frame to `out`.
pub fn encode(ts_ms: u64, data: &[u8], out: &mut Vec<u8>) {
    let data = &data[..data.len().min(MAX_FRAME)];
    out.extend_from_slice(&ts_ms.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

/// Frames out of a byte stream that arrives in pieces. Holds at most one
/// partial frame.
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
    at: usize,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    /// Add bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.at > 0 && self.at == self.buf.len() {
            self.buf.clear();
            self.at = 0;
        } else if self.at > 64 * 1024 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, `Ok(None)` when more bytes are needed, `Err`
    /// when the stream is broken (a frame longer than [`MAX_FRAME`]).
    pub fn next_frame(&mut self) -> Result<Option<(u64, &[u8])>, String> {
        let rest = &self.buf[self.at..];
        if rest.len() < 12 {
            return Ok(None);
        }
        let ts = u64::from_le_bytes(rest[..8].try_into().unwrap_or_default());
        let len = u32::from_le_bytes(rest[8..12].try_into().unwrap_or_default()) as usize;
        if len > MAX_FRAME {
            return Err(format!("the capture helper sent a {len}-byte frame"));
        }
        if rest.len() < 12 + len {
            return Ok(None);
        }
        let start = self.at + 12;
        self.at = start + len;
        Ok(Some((ts, &self.buf[start..start + len])))
    }

    /// Bytes held now (a bound for the tests).
    pub fn held(&self) -> usize {
        self.buf.len()
    }
}

/// An interface name the helper accepts: what Linux allows (at most 15
/// bytes, no `/` or space), nothing that could read as an option.
pub fn valid_device(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'@'))
}

/// Whether this process is the capture helper: started from
/// [`crate::install::HELPER`]. Then `main` runs [`helper_main`] and
/// nothing else.
pub fn is_helper_exe() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    std::fs::read_link("/proc/self/exe").is_ok_and(|p| {
        let p = p.to_string_lossy();
        p.strip_suffix(" (deleted)").unwrap_or(&p) == crate::install::HELPER
    })
}

/// The helper: `earwig-capture <interface>`. Returns the exit code.
/// What woke the helper's loop: [`wait`] (Linux, where the helper runs).
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// The capture has packets to read.
    Packets,
    /// earwig closed its end of the pipe (or the pipe broke): stop.
    ReaderGone,
    /// Nothing within the tick: look at the parent, then wait again.
    Tick,
}

/// Waits at most `tick_ms` for packets on `capture` while watching
/// `out`, the pipe to earwig: a reader that went away shows as an error
/// on the write end even when no packet is ever written, so an idle
/// interface never keeps the helper alive after earwig.
#[cfg(target_os = "linux")]
pub fn wait(capture: i32, out: i32, tick_ms: i32) -> Wake {
    let mut fds = [
        libc::pollfd {
            fd: capture,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: out,
            events: 0,
            revents: 0,
        },
    ];
    // SAFETY: two valid pollfd entries, which outlive the call.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, tick_ms) };
    if n < 0 {
        // EINTR and the like: count it as a tick.
        return Wake::Tick;
    }
    if fds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Wake::ReaderGone;
    }
    // Readable, or broken: reading says which (a broken capture's read
    // fails with its reason).
    if fds[0].revents & (libc::POLLIN | libc::POLLERR | libc::POLLNVAL) != 0 {
        return Wake::Packets;
    }
    Wake::Tick
}

#[cfg(all(target_os = "linux", feature = "pcap"))]
pub fn helper_main(args: &[String]) -> i32 {
    live::run(args)
}

/// The helper where there is none (not Linux, or no `pcap` feature).
#[cfg(not(all(target_os = "linux", feature = "pcap")))]
pub fn helper_main(_args: &[String]) -> i32 {
    eprintln!("earwig-capture: this build has no capture helper (Linux with packet capture only)");
    2
}

#[cfg(all(target_os = "linux", feature = "pcap"))]
mod live {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    use super::{Wake, encode, header_line, valid_device, wait};

    /// How long one wait lasts before the helper looks at its parent.
    const TICK_MS: i32 = 200;

    /// Drop every capability: once the capture is open, the helper needs
    /// none (`capset` with empty sets).
    fn drop_capabilities() -> bool {
        #[repr(C)]
        struct Header {
            version: u32,
            pid: i32,
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Data {
            effective: u32,
            permitted: u32,
            inheritable: u32,
        }
        let mut h = Header {
            // _LINUX_CAPABILITY_VERSION_3
            version: 0x2008_0522,
            pid: 0,
        };
        let d = [Data {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        }; 2];
        // SAFETY: capset with a version-3 header and two data words.
        unsafe { libc::syscall(libc::SYS_capset, &mut h as *mut Header, d.as_ptr()) == 0 }
    }

    fn fail(msg: &str) -> i32 {
        eprintln!("earwig-capture: {msg}");
        1
    }

    pub(super) fn run(args: &[String]) -> i32 {
        let [dev] = args else {
            return fail(
                "usage: earwig-capture <interface> (earwig runs this; it is not for direct use)",
            );
        };
        if !valid_device(dev) {
            return fail(&format!("not an interface name: {dev:?}"));
        }
        // SAFETY: no preconditions.
        let parent = unsafe { libc::getppid() };
        let cap = pcap::Capture::from_device(dev.as_str())
            .map(|c| {
                c.promisc(false)
                    .immediate_mode(true)
                    .snaplen(65_535)
                    .buffer_size(4 << 20)
            })
            .and_then(|c| c.open());
        let mut cap = match cap {
            Ok(c) => c,
            Err(e) => return fail(&format!("cannot capture on {dev}: {e}")),
        };
        if let Err(e) = cap.filter("tcp or udp", true) {
            return fail(&format!("cannot filter on {dev}: {e}"));
        }
        if !drop_capabilities() {
            return fail("cannot drop the raw-socket capability after opening; stopping");
        }
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let dlt = cap.get_datalink().0;
        if out
            .write_all(header_line(dlt).as_bytes())
            .and_then(|_| out.flush())
            .is_err()
        {
            return 0;
        }
        // Non-blocking reads after a poll that also watches the pipe: an
        // idle interface must not keep the helper alive after earwig.
        let mut cap = match cap.setnonblock() {
            Ok(c) => c,
            Err(e) => return fail(&format!("cannot read {dev} without blocking: {e}")),
        };
        let capture_fd = cap.as_raw_fd();
        let out_fd = std::io::stdout().as_raw_fd();
        let mut buf = Vec::with_capacity(70_000);
        loop {
            // SAFETY: no preconditions.
            if unsafe { libc::getppid() } != parent {
                // earwig is gone (this was handed to init or a subreaper).
                return 0;
            }
            match wait(capture_fd, out_fd, TICK_MS) {
                Wake::ReaderGone => return 0,
                Wake::Tick => continue,
                Wake::Packets => {}
            }
            loop {
                match cap.next_packet() {
                    Ok(p) => {
                        let s = u64::try_from(p.header.ts.tv_sec).unwrap_or(0);
                        let us = u64::try_from(p.header.ts.tv_usec).unwrap_or(0);
                        buf.clear();
                        encode(s * 1000 + us / 1000, p.data, &mut buf);
                        if out.write_all(&buf).and_then(|_| out.flush()).is_err() {
                            // The reader went away.
                            return 0;
                        }
                    }
                    // Nothing more for now.
                    Err(pcap::Error::TimeoutExpired | pcap::Error::NoMorePackets) => break,
                    Err(e) => return fail(&format!("capture on {dev} stopped: {e}")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    fn pipe() -> (i32, i32) {
        let mut fds = [0i32; 2];
        // SAFETY: a two-int array for pipe(2).
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        (fds[0], fds[1])
    }

    #[cfg(target_os = "linux")]
    fn close(fd: i32) {
        // SAFETY: an fd this test opened and closes once.
        unsafe { libc::close(fd) };
    }

    /// An idle capture and earwig gone: the helper must notice without a
    /// packet to write (it used to block in the capture's read and
    /// outlive earwig, handed to init).
    #[test]
    #[cfg(target_os = "linux")]
    fn an_idle_helper_sees_earwig_go_and_packets_wake_it() {
        let (cap_r, cap_w) = pipe(); // stands in for the capture's socket
        let (out_r, out_w) = pipe(); // the pipe to earwig
        assert_eq!(wait(cap_r, out_w, 50), Wake::Tick);
        // A packet arrives.
        // SAFETY: one byte from a live buffer to a pipe this test owns.
        assert_eq!(unsafe { libc::write(cap_w, b"x".as_ptr().cast(), 1) }, 1);
        assert_eq!(wait(cap_r, out_w, 50), Wake::Packets);
        // earwig goes, with nothing ever written: seen at once, even with
        // packets waiting.
        close(out_r);
        let t = std::time::Instant::now();
        assert_eq!(wait(cap_r, out_w, 5_000), Wake::ReaderGone);
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
        for fd in [cap_r, cap_w, out_w] {
            close(fd);
        }
    }

    #[test]
    fn frames_survive_any_split() {
        let mut wire = header_line(1).into_bytes();
        let body_at = wire.len();
        encode(1_700_000_000_123, b"first", &mut wire);
        encode(1_700_000_000_124, &[], &mut wire);
        encode(1_700_000_000_125, &vec![7u8; 70_000], &mut wire);
        let line_end = wire.iter().position(|b| *b == b'\n').unwrap();
        assert_eq!(
            parse_header(std::str::from_utf8(&wire[..=line_end]).unwrap()),
            Ok(1)
        );
        for step in [1, 3, 11, 12, 13, 4096, wire.len()] {
            let mut d = Decoder::new();
            let mut got = Vec::new();
            for chunk in wire[body_at..].chunks(step) {
                d.push(chunk);
                while let Some((ts, data)) = d.next_frame().unwrap() {
                    got.push((ts, data.len(), data.first().copied()));
                }
            }
            assert_eq!(
                got,
                [
                    (1_700_000_000_123, 5, Some(b'f')),
                    (1_700_000_000_124, 0, None),
                    (1_700_000_000_125, 70_000, Some(7)),
                ],
                "step {step}"
            );
            // Nothing piles up: at most one frame's worth is held.
            assert!(d.held() <= 2 * 70_100, "{}", d.held());
        }
    }

    #[test]
    fn broken_streams_are_errors_not_panics() {
        let mut d = Decoder::new();
        let mut w = Vec::new();
        w.extend_from_slice(&0u64.to_le_bytes());
        w.extend_from_slice(&u32::MAX.to_le_bytes());
        d.push(&w);
        assert!(d.next_frame().is_err());
        // Too long data is cut to the bound when written.
        let mut w = Vec::new();
        encode(0, &vec![0u8; MAX_FRAME + 10], &mut w);
        assert_eq!(w.len(), 12 + MAX_FRAME);
        assert!(parse_header("earwig-capture 1 1\n").is_ok());
        assert!(
            parse_header("earwig-capture 99 1\n")
                .unwrap_err()
                .contains("earwig install")
        );
        assert!(parse_header("something else\n").is_err());
        assert!(parse_header("earwig-capture 1 x\n").is_err());
        assert!(parse_header("").is_err());
    }

    #[test]
    fn interface_names() {
        for ok in [
            "lo",
            "eth0",
            "wlp3s0",
            "enp0s31f6",
            "veth1@if2",
            "br-1a2b3c4d5e6f",
        ] {
            assert!(valid_device(ok), "{ok}");
        }
        for bad in ["", "-i", "a b", "a/b", "x;rm", "ünï", "0123456789abcdef"] {
            assert!(!valid_device(bad), "{bad}");
        }
        // Tests never run from the helper's path.
        assert!(!is_helper_exe());
        assert_ne!(helper_main(&[]), 0);
    }
}
