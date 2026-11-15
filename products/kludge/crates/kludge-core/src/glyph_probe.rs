//! Measure how wide this terminal draws ambiguous-width glyphs.
//!
//! Runs once per attach, on the client (or the standalone process),
//! after raw mode + the alternate screen are up and before the first
//! frame. Writes [`kludge_ipc::glyphs::build_probe_bytes`] in one go,
//! collects the cursor-position replies for up to [`TIMEOUT`], then
//! drains whatever else is pending on the tty so no stray reply byte
//! can later be parsed as a keystroke (the image-probe hazard in the
//! root CLAUDE.md). With no responder (a bare `script(1)` pty, tests)
//! the timeout yields an empty [`GlyphWidths`] and frames go out
//! untouched.
//!
//! `scripts/termprobe.py` is the standalone diagnostic for the same
//! question, with per-glyph output.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use kludge_ipc::GlyphWidths;
use kludge_ipc::glyphs::{build_probe_bytes, classify, parse_cpr_replies, probe_chars};

/// Total wait for the probe's replies.
pub const TIMEOUT: Duration = Duration::from_millis(400);

/// How long the tty must stay quiet before the drain is done.
const DRAIN_QUIET: Duration = Duration::from_millis(30);

/// Probe the terminal on stdin/stdout. Must run in raw mode.
pub fn probe() -> GlyphWidths {
    let fd = libc::STDIN_FILENO;
    // SAFETY: isatty only inspects the descriptors.
    if unsafe { libc::isatty(fd) == 0 || libc::isatty(libc::STDOUT_FILENO) == 0 } {
        return GlyphWidths::default();
    }
    let mut out = io::stdout();
    if out
        .write_all(&build_probe_bytes())
        .and_then(|_| out.flush())
        .is_err()
    {
        return GlyphWidths::default();
    }
    let expected = probe_chars().len();
    let deadline = Instant::now() + TIMEOUT;
    let mut replies = Vec::new();
    while parse_cpr_replies(&replies).len() < expected {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !read_some(fd, left, &mut replies) {
            break;
        }
    }
    // Swallow anything still in flight: late replies, partial ones.
    let mut junk = Vec::new();
    let drain_deadline = Instant::now() + TIMEOUT;
    while Instant::now() < drain_deadline && read_some(fd, DRAIN_QUIET, &mut junk) {}
    classify(&parse_cpr_replies(&replies))
}

/// Wait up to `timeout` for input on `fd` and append what's there.
/// False on timeout, EOF or error.
fn read_some(fd: i32, timeout: Duration, into: &mut Vec<u8>) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
    // SAFETY: one valid pollfd, count 1.
    let n = unsafe { libc::poll(&mut pfd, 1, ms) };
    if n <= 0 || pfd.revents & libc::POLLIN == 0 {
        return false;
    }
    let mut buf = [0u8; 512];
    // SAFETY: buf is valid for buf.len() bytes.
    let got = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if got <= 0 {
        return false;
    }
    into.extend_from_slice(&buf[..got as usize]);
    true
}
