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
//!
//! [`terminal_answers`] (8.20.0) asks first whether anything answers at
//! all; with no answer neither this probe nor the image picker's runs.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use kludge_ipc::GlyphWidths;
use kludge_ipc::glyphs::{build_probe_bytes, classify, parse_cpr_replies, probe_chars};

/// Total wait for the probe's replies.
pub const TIMEOUT: Duration = Duration::from_millis(400);

/// How long the tty must stay quiet before the drain is done.
const DRAIN_QUIET: Duration = Duration::from_millis(30);

/// How long [`terminal_answers`] waits for the status report. A local
/// terminal answers in well under 10 ms, one over ssh in a round trip.
pub const ANSWER_WAIT: Duration = Duration::from_millis(600);

/// Does anything answer queries on this tty? Writes a device status
/// report request (`CSI 5 n`) and waits up to [`ANSWER_WAIT`] for its
/// reply (`CSI 0 n` / `CSI 3 n`), then drains what else is pending (late
/// replies, keys typed during the start). No thread: nothing is left
/// reading the tty after it returns. Must run in raw mode - in canonical
/// mode the reply would wait for a newline. False when stdin / stdout is
/// not a terminal.
///
/// A Ply pane before any window shows it answers nothing (plyd drops
/// every reply until a window attaches), and that is where Pluck starts
/// `kludge debug --project` (8.20.0; see `probe_terminal` in main.rs).
pub fn terminal_answers() -> bool {
    terminal_answers_within(ANSWER_WAIT)
}

fn terminal_answers_within(wait: Duration) -> bool {
    let fd = libc::STDIN_FILENO;
    // SAFETY: isatty only inspects the descriptors.
    if unsafe { libc::isatty(fd) == 0 || libc::isatty(libc::STDOUT_FILENO) == 0 } {
        return false;
    }
    let mut out = io::stdout();
    if out.write_all(b"\x1b[5n").and_then(|_| out.flush()).is_err() {
        return false;
    }
    let deadline = Instant::now() + wait;
    let mut got = Vec::new();
    let mut answered = false;
    while !answered {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !read_some(fd, left, &mut got) {
            break;
        }
        answered = has_status_reply(&got);
    }
    let mut junk = Vec::new();
    let drain_deadline = Instant::now() + DRAIN_QUIET * 4;
    while Instant::now() < drain_deadline && read_some(fd, DRAIN_QUIET, &mut junk) {}
    answered
}

/// `bytes` hold a device status report's reply (`ESC [ 0 n`, or `ESC [ 3
/// n` from a terminal reporting a malfunction - still an answer).
fn has_status_reply(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|w| w == b"\x1b[0n" || w == b"\x1b[3n")
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// The status reply is found among other bytes (a key typed during
    /// the start, a CPR); a key or a partial reply is no answer.
    #[test]
    fn the_status_reply_is_found_among_other_bytes() {
        assert!(has_status_reply(b"\x1b[0n"));
        assert!(has_status_reply(b"\x1b[B\x1b[12;1R\x1b[0n"));
        assert!(has_status_reply(b"\x1b[3n"));
        assert!(!has_status_reply(b"\x1b[B\x1b[A"));
        assert!(!has_status_reply(b"\x1b[0"));
        assert!(!has_status_reply(b""));
    }

    /// No terminal (the test's stdin is not one): no answer, nothing
    /// written.
    #[test]
    fn no_terminal_is_no_answer() {
        // SAFETY: isatty only inspects the descriptor.
        if unsafe { libc::isatty(libc::STDIN_FILENO) } == 0 {
            assert!(!terminal_answers_within(Duration::from_secs(5)));
        }
    }
}
