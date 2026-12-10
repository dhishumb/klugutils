//! The log keeps the last hour, and warnings, errors, panics and the
//! record of the desk the last day. A window manager's log is for "what
//! just happened", and kept longer it is a diary of the user's day: which
//! apps, when; a warning or an error is kept longer so that a failure
//! overnight, or a window that refused its frame during a meeting, still
//! leaves a trace hours later, and so are the lines that say what a dock,
//! an unlock or a restore did (`screens:`, `desk …`, `session:`,
//! `layout:`, profile saves and restores): they name monitors and
//! workspaces, never a window's title, and without them a dock that went
//! wrong in the morning had no trace by lunch. launchd
//! holds the file open for append as our stdout and stderr, so it cannot
//! be rotated by rename; instead the file is rewritten in place with the
//! lines still kept, and launchd's next append lands after them. A line
//! another thread writes between the read and the rewrite is lost; that is
//! a few lines an hour at worst.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub const KEEP: Duration = Duration::from_secs(60 * 60);
pub const KEEP_ERRORS: Duration = Duration::from_secs(24 * 60 * 60);
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// Keep the records stamped at or after `cutoff`, and the warning, error
/// and panic records at or after `error_cutoff` (RFC 3339 UTC, compared to the
/// second). A record is a stamped line and the unstamped lines after it (a
/// panic's message and backtrace). Returns the bytes dropped.
pub fn trim(path: &Path, cutoff: &str, error_cutoff: &str) -> io::Result<usize> {
    let body = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let kept = kept(&body, to_second(cutoff), to_second(error_cutoff));
    if kept.len() == body.len() {
        return Ok(0);
    }
    let mut f = fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(0)?;
    f.write_all(&kept)?;
    Ok(body.len() - kept.len())
}

fn to_second(t: &str) -> &[u8] {
    &t.as_bytes()[..t.len().min(19)]
}

fn kept(body: &[u8], cutoff: &[u8], error_cutoff: &[u8]) -> Vec<u8> {
    // A line still being written (no newline yet) always stays.
    let done = body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(body.len());
    let mut record: Vec<&[u8]> = Vec::new();
    let flush = |record: &mut Vec<&[u8]>, out: &mut Vec<u8>| {
        let keep = record.first().and_then(|l| stamp(l)).is_some_and(|s| {
            s >= cutoff || (s >= error_cutoff && record.iter().any(|l| kept_a_day(l)))
        });
        if keep {
            record.iter().for_each(|l| out.extend_from_slice(l));
        }
        record.clear();
    };
    for line in body[..done].split_inclusive(|&b| b == b'\n') {
        if stamp(line).is_some() {
            flush(&mut record, &mut out);
        }
        record.push(line);
    }
    flush(&mut record, &mut out);
    out.extend_from_slice(&body[done..]);
    out
}

/// A `WARN` or `ERROR` line, or the default panic message (`thread 'main'
/// panicked at …`) that follows the panic hook's own error line. Warnings
/// are what a tile out of place leaves behind ("refuses its frame", "app
/// errors on every frame write"); cut after an hour, an overlap seen at
/// work had no trace by the time anyone looked.
fn kept_a_day(line: &[u8]) -> bool {
    let plain = strip_colour(line);
    let mut words = plain.split(|&b| b == b' ').filter(|w| !w.is_empty());
    let _stamp = words.next();
    match words.next() {
        Some(b"ERROR" | b"WARN") => return true,
        Some(b"INFO") => {
            // The message is what follows the level.
            let at = plain
                .windows(5)
                .position(|w| w == b"INFO ")
                .map_or(plain.len(), |i| i + 5);
            let msg = plain[at..].trim_ascii_start();
            if DESK_RECORD.iter().any(|p| msg.starts_with(p)) {
                return true;
            }
        }
        _ => {}
    }
    plain.windows(12).any(|w| w == b"panicked at ")
}

/// The starts of the info lines that record what happened to the desk:
/// a change of monitors, the session going and coming back, a profile or
/// desk saved or restored, the layout asserted again, a new window given
/// a workspace of its own or declined one, a window left unmanaged.
const DESK_RECORD: [&[u8]; 11] = [
    b"screens:",
    b"desk ",
    b"desk:",
    b"session:",
    b"layout:",
    b"profile ",
    b"profile:",
    b"saved profile",
    b"restor",
    b"own workspace:",
    b"not managed:",
];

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

fn strip_colour(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        if line[i] == 0x1b {
            i += line[i..]
                .iter()
                .position(|&b| b == b'm')
                .map_or(line.len(), |e| e + 1);
        } else {
            out.push(line[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: &str = "2026-11-05T15:00:00Z";
    const DAY: &str = "2026-11-04T16:00:00Z";

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("tatami-logtrim-{tag}-{}", std::process::id()))
    }

    #[test]
    fn keeps_the_last_hour_and_what_belongs_to_it() {
        let p = scratch("hour");
        let old = "2026-11-05T13:59:59.900000Z  INFO old\n\
                   \x1b[2m2026-11-05T14:30:00.000001Z\x1b[0m \x1b[32m INFO\x1b[0m old, in colour\n\
                   a stray line of the old record\n";
        let new = "\x1b[2m2026-11-05T15:00:00.000001Z\x1b[0m \x1b[33m WARN\x1b[0m new, in colour\n\
                   a stray line of the new record\n\
                   2026-11-05T15:59:00.000000Z  INFO newer\n";
        fs::write(&p, format!("{old}{new}")).unwrap();
        assert_eq!(trim(&p, HOUR, DAY).unwrap(), old.len());
        assert_eq!(fs::read_to_string(&p).unwrap(), new);
        assert_eq!(trim(&p, HOUR, DAY).unwrap(), 0, "nothing more to cut");
        fs::remove_file(&p).unwrap();
    }

    #[test]
    fn warnings_errors_and_panics_stay_a_day() {
        let p = scratch("day");
        let error = "\x1b[2m2026-11-05T03:00:00.000000Z\x1b[0m \x1b[31mERROR\x1b[0m config: bad\n";
        let warn = "2026-11-05T03:30:00.000000Z  WARN window refuses its frame\n";
        let panic = "2026-11-05T04:00:00.000000Z ERROR panic: panicked at src/x.rs:1:1:\n\
                     boom\n\
                     note: run with `RUST_BACKTRACE=1`\n";
        let bare_panic = "2026-11-05T05:00:00.000000Z  INFO about to fail\n\
                          thread 'main' panicked at src/y.rs:2:2:\n\
                          boom\n";
        let new = "2026-11-05T15:30:00.000000Z  INFO new\n";
        fs::write(
            &p,
            format!(
                "2026-11-04T15:00:00.000000Z ERROR older than a day\n\
                 {error}\
                 {warn}\
                 2026-11-04T15:30:00.000000Z  WARN a warning older than a day\n\
                 {panic}\
                 2026-11-05T04:30:00.000000Z  INFO mentions ERROR later on\n\
                 {bare_panic}{new}"
            ),
        )
        .unwrap();
        trim(&p, HOUR, DAY).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{error}{warn}{panic}{bare_panic}{new}")
        );
        fs::remove_file(&p).unwrap();
    }

    #[test]
    fn what_a_dock_an_unlock_or_a_restore_did_stays_a_day() {
        let p = scratch("desk");
        let kept = "2026-11-05T03:00:00.000000Z  INFO screens: 1 Built-in 1512x982+0+0 lap\n\
                    2026-11-05T03:00:01.000000Z  INFO desk change decided: no saved layout for it from=a to=b\n\
                    2026-11-05T03:00:01.100000Z  INFO desk restored: its saved layout is in force\n\
                    2026-11-05T03:00:02.000000Z  INFO session: back; settling before reading the screens event=Unlocked\n\
                    2026-11-05T03:00:03.000000Z  INFO layout: laid out again with every give-up forgotten (the session is back)\n\
                    2026-11-05T03:00:04.000000Z  INFO saved profile work (12 windows)\n\
                    2026-11-05T03:00:05.000000Z  INFO restoring 12 windows from profile work\n\
                    2026-11-05T03:00:06.000000Z  INFO profile auto/x saved automatically\n\
                    \x1b[2m2026-11-05T03:00:07.000000Z\x1b[0m \x1b[32m INFO\x1b[0m restore: gave up waiting for windows app=com.a\n\
                    2026-11-05T03:00:07.100000Z  INFO own workspace: given app=com.google.Chrome subrole=AXStandardWindow size=1200x800 workspace=chrome how=made\n\
                    2026-11-05T03:00:07.200000Z  INFO own workspace: declined app=com.a subrole=AXDialog size=400x200 reason=it floats\n\
                    2026-11-05T03:00:07.300000Z  INFO not managed: the window is above the normal window layer app=com.microsoft.teams2 subrole=AXStandardWindow size=360x110\n";
        let dropped = "2026-11-05T03:00:08.000000Z  INFO tile is out of its slot; laying its workspace out again\n\
                       2026-11-05T03:00:09.000000Z  INFO a key mentions screens: here\n";
        let new = "2026-11-05T15:30:00.000000Z  INFO new\n";
        fs::write(&p, format!("{kept}{dropped}{new}")).unwrap();
        trim(&p, HOUR, DAY).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), format!("{kept}{new}"));
        fs::remove_file(&p).unwrap();
    }

    #[test]
    fn an_old_log_empties_but_a_line_being_written_stays() {
        let p = scratch("old");
        fs::write(&p, "2026-11-04T10:00:00.000000Z  INFO yesterday\n").unwrap();
        trim(&p, HOUR, DAY).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"");
        fs::write(
            &p,
            "2026-11-04T10:00:00.000000Z  INFO yesterday\n2026-11-05T15:3",
        )
        .unwrap();
        trim(&p, HOUR, DAY).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "2026-11-05T15:3");
        fs::remove_file(&p).unwrap();
        assert_eq!(trim(&p, HOUR, DAY).unwrap(), 0, "no log, no error");
    }
}
