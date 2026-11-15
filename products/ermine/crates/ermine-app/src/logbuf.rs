//! In-memory tail of the log for `ermine://log`: a `MakeWriter` that keeps the last lines
//! and forwards everything to stderr (`~/.ermine/ermine.log` once detached).
//!
//! Every line passes through `ermine_core::redact::text` on its way, so no URL in the log
//! keeps its query, fragment or user name and password, whatever a log call formats (a
//! sign-in callback's `?code=`, a reset link's token, `https://user:pass@host/`). Colour
//! codes (only to a terminal, `main.rs`) are taken out of the tail, and out of a line
//! that needed redacting: an escape right before a URL would hide where it starts.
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
        let text = String::from_utf8_lossy(&self.buf);
        let mut out = String::with_capacity(text.len());
        let mut tail = Vec::new();
        for line in text.split_inclusive('\n') {
            let (body, end) = match line.strip_suffix('\n') {
                Some(b) => (b, "\n"),
                None => (line, ""),
            };
            let plain = if body.contains('\u{1b}') {
                std::borrow::Cow::Owned(strip_ansi(body))
            } else {
                std::borrow::Cow::Borrowed(body)
            };
            let clean = ermine_core::redact::text(&plain);
            // The line as written (colours and all) unless redacting changed it.
            match &clean {
                std::borrow::Cow::Borrowed(_) => out.push_str(body),
                std::borrow::Cow::Owned(c) => out.push_str(c),
            }
            out.push_str(end);
            tail.push(clean.into_owned());
        }
        let _ = std::io::stderr().write_all(out.as_bytes());
        if let Ok(mut lines) = LINES.lock() {
            for line in tail {
                if lines.len() >= MAX_LINES {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        }
    }
}

/// Drop terminal colour codes.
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
    use tracing_subscriber::fmt::MakeWriter;

    /// What reaches stderr and the tail: no query, fragment or password of a URL.
    #[test]
    fn lines_are_redacted() {
        {
            let mut w = Tee.make_writer();
            w.write_all(b"\x1b[2murl\x1b[0m=\x1b[0mhttps://u:pw@a.example/cb?code=SECRET#t done\n")
                .unwrap();
        }
        let last = lines().pop().unwrap();
        assert_eq!(last, "url=https://a.example/cb?\u{2026}#\u{2026} done");
        assert!(!last.contains("SECRET") && !last.contains("pw"));
    }

    #[test]
    fn ansi_stripped() {
        assert_eq!(strip_ansi("\u{1b}[32mINFO\u{1b}[0m x"), "INFO x");
        assert_eq!(strip_ansi("plain"), "plain");
    }
}
