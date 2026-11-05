//! Reading a passphrase or a recovery secret: from the terminal with echo
//! off when stdin is one, else one line from stdin (one trailing newline
//! dropped). Never from argv or the environment. The text is zeroed when
//! dropped.

use std::io::{BufRead, IsTerminal};

use zeroize::Zeroizing;

/// The shortest passphrase `store export` accepts.
pub const MIN_PASSPHRASE: usize = 12;

/// One secret line. `confirm`: on a terminal, ask twice and require the
/// same text (stdin input is taken once: a script pipes it).
pub fn read(prompt: &str, confirm: bool) -> Result<Zeroizing<String>, String> {
    if std::io::stdin().is_terminal() {
        let first = tty_line(prompt)?;
        if confirm {
            let again = tty_line("Again: ")?;
            if *first != *again {
                return Err("the two entries differ".into());
            }
        }
        Ok(first)
    } else {
        let mut line = Zeroizing::new(String::new());
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("stdin: {e}"))?;
        Ok(Zeroizing::new(strip_newline(&line).to_string()))
    }
}

/// `text` without one trailing `\n` (or `\r\n`).
pub fn strip_newline(text: &str) -> &str {
    let t = text.strip_suffix('\n').unwrap_or(text);
    t.strip_suffix('\r').unwrap_or(t)
}

/// A passphrase long enough for an export (counted in characters).
pub fn long_enough(p: &str) -> bool {
    p.chars().count() >= MIN_PASSPHRASE
}

#[cfg(unix)]
fn tty_line(prompt: &str) -> Result<Zeroizing<String>, String> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|e| format!("/dev/tty: {e}"))?;
    let fd = tty.as_raw_fd();
    // SAFETY: tcgetattr/tcsetattr on a valid tty fd with a zeroed termios.
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
        return Err("cannot read the terminal's settings".into());
    }
    let mut quiet = old;
    quiet.c_lflag &= !libc::ECHO;
    quiet.c_lflag |= libc::ECHONL;
    let mut w = &tty;
    let _ = write!(w, "{prompt}");
    let _ = w.flush();
    unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) };
    let mut line = Zeroizing::new(String::new());
    let read = std::io::BufReader::new(&tty).read_line(&mut line);
    // SAFETY: as above; restores what was there.
    unsafe { libc::tcsetattr(fd, libc::TCSANOW, &old) };
    read.map_err(|e| format!("/dev/tty: {e}"))?;
    Ok(Zeroizing::new(strip_newline(&line).to_string()))
}

#[cfg(not(unix))]
fn tty_line(_prompt: &str) -> Result<Zeroizing<String>, String> {
    Err("reading a hidden line from the terminal is macOS only; pipe it on stdin".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_trailing_newline_is_dropped_and_length_counts_characters() {
        assert_eq!(strip_newline("pass\n"), "pass");
        assert_eq!(strip_newline("pass\r\n"), "pass");
        assert_eq!(strip_newline("pass\n\n"), "pass\n");
        assert_eq!(strip_newline("pass"), "pass");
        assert!(!long_enough("elevenchars"));
        assert!(long_enough("twelve chars"));
        assert!(long_enough("éééééééééééé"));
    }
}
