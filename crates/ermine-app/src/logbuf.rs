//! In-memory tail of the log for `ermine://log`: a `MakeWriter` that keeps the last lines
//! and forwards everything to stderr.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;

const MAX_LINES: usize = 2000;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Lines retained and their bytes (`ermine://version`'s counters).
pub fn size() -> (usize, usize) {
    LINES
        .lock()
        .map(|l| (l.len(), l.iter().map(String::len).sum()))
        .unwrap_or_default()
}

/// The retained log lines, oldest first.
pub fn lines() -> Vec<String> {
    LINES
        .lock()
        .map(|l| l.iter().cloned().collect())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Default)]
pub struct Tee;

pub struct TeeWriter {
    buf: Vec<u8>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Tee {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter { buf: Vec::new() }
    }
}

impl Write for TeeWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for TeeWriter {
    fn drop(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let _ = std::io::stderr().write_all(&self.buf);
        let text = String::from_utf8_lossy(&self.buf);
        if let Ok(mut lines) = LINES.lock() {
            for line in text.lines() {
                if lines.len() >= MAX_LINES {
                    lines.pop_front();
                }
                lines.push_back(strip_ansi(line));
            }
        }
    }
}

/// Drop terminal color codes (the stderr output keeps them).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_stripped() {
        assert_eq!(strip_ansi("\u{1b}[32mINFO\u{1b}[0m x"), "INFO x");
        assert_eq!(strip_ansi("plain"), "plain");
    }
}
