//! The log keeps the last hour. A window manager's log is for "what just
//! happened", and kept longer it is a diary of the user's day: which apps,
//! when. launchd holds the file open for append as our stdout and stderr,
//! so it cannot be rotated by rename; instead the lines older than the
//! cutoff are cut from the front in place, and launchd's next append lands
//! after what is left. A line another thread writes between the read and
//! the rewrite is lost; that is a few lines an hour at worst.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub const KEEP: Duration = Duration::from_secs(60 * 60);
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// Drop every line before the first one stamped at or after `cutoff`
/// (RFC 3339 UTC, compared to the second). Lines without a stamp (a
/// panic's backtrace) go with the stamped line before them. Returns the
/// bytes dropped.
pub fn trim(path: &Path, cutoff: &str) -> io::Result<usize> {
    let body = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let keep_from = first_kept(&body, cutoff);
    if keep_from == 0 {
        return Ok(0);
    }
    let mut f = fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(0)?;
    f.write_all(&body[keep_from..])?;
    Ok(keep_from)
}

fn first_kept(body: &[u8], cutoff: &str) -> usize {
    let cutoff = &cutoff.as_bytes()[..cutoff.len().min(19)];
    let mut at = 0;
    for line in body.split_inclusive(|&b| b == b'\n') {
        if stamp(line).is_some_and(|s| s >= cutoff) {
            return at;
        }
        at += line.len();
    }
    // Only a line still being written is never dropped.
    if body.ends_with(b"\n") {
        body.len()
    } else {
        body.len() - body.rsplit(|&b| b == b'\n').next().map_or(0, <[u8]>::len)
    }
}

/// `2026-11-05T17:48:08` from the start of a line, past any colour codes
/// a log from before plain output still has.
fn stamp(mut line: &[u8]) -> Option<&[u8]> {
    while line.first() == Some(&0x1b) {
        let end = line.iter().position(|&b| b == b'm')?;
        line = &line[end + 1..];
    }
    let s = line.get(..19)?;
    (s[..4].iter().all(u8::is_ascii_digit) && s[4] == b'-' && s[10] == b'T').then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("tatami-logtrim-{tag}-{}", std::process::id()))
    }

    #[test]
    fn keeps_the_last_hour_and_what_belongs_to_it() {
        let p = scratch("hour");
        let old = "2026-11-05T13:59:59.900000Z  INFO old\n\
                   \x1b[2m2026-11-05T14:30:00.000001Z\x1b[0m \x1b[32m INFO\x1b[0m old, in colour\n\
                   thread 'main' panicked at old\n";
        let new = "\x1b[2m2026-11-05T15:00:00.000001Z\x1b[0m \x1b[33m WARN\x1b[0m new, in colour\n\
                   thread 'main' panicked at new\n\
                   2026-11-05T15:59:00.000000Z  INFO newer\n";
        fs::write(&p, format!("{old}{new}")).unwrap();
        assert_eq!(trim(&p, "2026-11-05T15:00:00Z").unwrap(), old.len());
        assert_eq!(fs::read_to_string(&p).unwrap(), new);
        assert_eq!(
            trim(&p, "2026-11-05T15:00:00Z").unwrap(),
            0,
            "nothing more to cut"
        );
        fs::remove_file(&p).unwrap();
    }

    #[test]
    fn an_old_log_empties_but_a_line_being_written_stays() {
        let p = scratch("old");
        fs::write(&p, "2026-11-04T10:00:00.000000Z  INFO yesterday\n").unwrap();
        trim(&p, "2026-11-05T15:00:00Z").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"");
        fs::write(
            &p,
            "2026-11-04T10:00:00.000000Z  INFO yesterday\n2026-11-05T15:3",
        )
        .unwrap();
        trim(&p, "2026-11-05T15:00:00Z").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "2026-11-05T15:3");
        fs::remove_file(&p).unwrap();
        assert_eq!(
            trim(&p, "2026-11-05T15:00:00Z").unwrap(),
            0,
            "no log, no error"
        );
    }
}
