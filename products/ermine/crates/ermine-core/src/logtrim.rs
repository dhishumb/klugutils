//! How long a log line is kept: an hour, and an error or a panic a day (the rules of
//! Tatami 1.3.4, shared by the dhishumb products). A browser's log kept for long is a
//! diary of the user's day; an error is kept longer so that a failure overnight still
//! leaves a trace in the morning.
//!
//! A record is a stamped line and the unstamped lines after it (a panic's message and
//! backtrace, a multi-line value), and it is kept or dropped as a whole, by the stamp of
//! its first line. Two stamps are understood:
//! - Ermine's own (`ermine.log`, tracing's RFC 3339 in UTC, maybe after colour codes):
//!   `2026-11-05T15:00:00.123456Z  INFO ermine_app::shell: …`; an error is an `ERROR`
//!   line or one with Rust's `panicked at `;
//! - Chromium's (`cef.log`, local time, no year):
//!   `[12345:259:1105/160012.345678:WARNING:file.cc(12)] …`; an error is `ERROR` or
//!   `FATAL`.
//!
//! Lines before the first stamp belong to no record and go with the first trim. A line
//! still being written (no newline yet) always stays. Every kept line is also passed
//! through [`crate::redact::text`]: Chromium writes its log itself, so this is where its
//! URLs lose their queries; Ermine's own lines were redacted when they were written and
//! come out the same.
//!
//! The file I/O is the browser's (`ermine-app/src/logfiles.rs`): it rewrites the file in
//! place, which works because every writer appends (`O_APPEND`).

use std::borrow::Cow;

/// Every line is kept this long (seconds).
pub const KEEP: i64 = 60 * 60;
/// Error and panic records are kept this long (seconds).
pub const KEEP_ERRORS: i64 = 24 * 60 * 60;
/// How often a running Ermine trims its logs (seconds).
pub const EVERY: u64 = 5 * 60;

/// The moment of a trim: `now` in Unix seconds and the local time zone's offset from UTC
/// in seconds (east positive), for Chromium's local-time stamps.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now: i64,
    pub utc_offset: i64,
}

/// `body` without the records older than [`KEEP`] (errors: [`KEEP_ERRORS`]) and with its
/// URLs redacted, or None when nothing changes.
pub fn trim(body: &[u8], clock: Clock) -> Option<Vec<u8>> {
    let cutoff = clock.now - KEEP;
    let error_cutoff = clock.now - KEEP_ERRORS;
    // A line still being written (no newline yet) always stays, as it is.
    let done = body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(body.len());
    let mut record: Vec<&[u8]> = Vec::new();
    let flush = |record: &mut Vec<&[u8]>, out: &mut Vec<u8>| {
        let keep = record
            .first()
            .and_then(|l| stamp_time(l, clock))
            .is_some_and(|t| {
                t >= cutoff || (t >= error_cutoff && record.iter().any(|l| is_error(l)))
            });
        if keep {
            for line in record.iter() {
                match String::from_utf8_lossy(line) {
                    Cow::Borrowed(s) => out.extend_from_slice(crate::redact::text(s).as_bytes()),
                    Cow::Owned(s) => out.extend_from_slice(crate::redact::text(&s).as_bytes()),
                }
            }
        }
        record.clear();
    };
    for line in body[..done].split_inclusive(|&b| b == b'\n') {
        if stamp_time(line, clock).is_some() {
            flush(&mut record, &mut out);
        }
        record.push(line);
    }
    flush(&mut record, &mut out);
    out.extend_from_slice(&body[done..]);
    (out != body).then_some(out)
}

/// The Unix time of the stamp at the start of `line`, if it has one.
pub fn stamp_time(line: &[u8], clock: Clock) -> Option<i64> {
    let line = skip_colour(line);
    if line.first() == Some(&b'[') {
        return chromium_time(line, clock);
    }
    // 2026-11-05T15:00:00
    let s = line.get(..19)?;
    if !(s[4] == b'-' && s[7] == b'-' && s[10] == b'T' && s[13] == b':' && s[16] == b':') {
        return None;
    }
    let n = |a: usize, b: usize| num(&s[a..b]);
    let days = days_from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?)?;
    Some(days * 86_400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}

/// `[pid:tid:MMDD/HHMMSS.micros:LEVEL:…]`: the field with a `/` in the bracket. Local
/// time without a year: the year that puts it at most a day after `now`.
fn chromium_time(line: &[u8], clock: Clock) -> Option<i64> {
    let end = line.iter().position(|&b| b == b']')?;
    let field = line[1..end]
        .split(|&b| b == b':')
        .find(|f| f.len() >= 11 && f[4] == b'/')?;
    let n = |a: usize, b: usize| num(&field[a..b]);
    let (mo, d, h, mi, s) = (n(0, 2)?, n(2, 4)?, n(5, 7)?, n(7, 9)?, n(9, 11)?);
    let year = civil_year(clock.now + clock.utc_offset);
    let at = |y: i64| {
        days_from_civil(y, mo, d)
            .map(|days| days * 86_400 + h * 3600 + mi * 60 + s - clock.utc_offset)
    };
    let t = at(year)?;
    if t > clock.now + 86_400 {
        at(year - 1)
    } else {
        Some(t)
    }
}

/// An error or panic line of either log.
fn is_error(line: &[u8]) -> bool {
    let plain = strip_colour(line);
    if plain.first() == Some(&b'[') {
        let end = plain.iter().position(|&b| b == b']').unwrap_or(plain.len());
        let head = &plain[..end];
        return contains(head, b":ERROR:") || contains(head, b":FATAL:");
    }
    let mut words = plain.split(|&b| b == b' ').filter(|w| !w.is_empty());
    words.nth(1) == Some(b"ERROR".as_slice()) || contains(&plain, b"panicked at ")
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn num(digits: &[u8]) -> Option<i64> {
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(digits.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
}

fn skip_colour(mut line: &[u8]) -> &[u8] {
    while line.first() == Some(&0x1b) {
        match line.iter().position(|&b| b == b'm') {
            Some(end) => line = &line[end + 1..],
            None => return line,
        }
    }
    line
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

/// Days since 1970-01-01 of a civil date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The civil year of a Unix time.
fn civil_year(t: i64) -> i64 {
    let z = t.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let y = yoe + era * 400;
    if mp >= 10 { y + 1 } else { y }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-05T16:00:00Z, in a zone one hour east of UTC.
    const CLOCK: Clock = Clock {
        now: 1_793_894_400,
        utc_offset: 3600,
    };

    fn trimmed(body: &str) -> String {
        match trim(body.as_bytes(), CLOCK) {
            Some(b) => String::from_utf8(b).unwrap(),
            None => body.to_string(),
        }
    }

    #[test]
    fn the_clock_is_what_the_tests_say() {
        assert_eq!(
            stamp_time(b"2026-11-05T16:00:00.000000Z  INFO x", CLOCK),
            Some(CLOCK.now)
        );
        assert_eq!(civil_year(CLOCK.now), 2026);
        // Chromium's local 17:00 is 16:00 UTC.
        assert_eq!(
            stamp_time(b"[1:2:1105/170000.000000:WARNING:a.cc(1)] x", CLOCK),
            Some(CLOCK.now)
        );
    }

    #[test]
    fn keeps_the_last_hour_and_what_belongs_to_it() {
        let old = "2026-11-05T14:59:59.900000Z  INFO old\n\
                   \x1b[2m2026-11-05T14:30:00.000001Z\x1b[0m \x1b[32m INFO\x1b[0m old, in colour\n\
                   a continuation line of the old record\n";
        let new = "\x1b[2m2026-11-05T15:00:00.000001Z\x1b[0m \x1b[33m WARN\x1b[0m new\n\
                   a continuation line of the new record\n\
                   2026-11-05T15:59:00.000000Z  INFO newer\n";
        assert_eq!(trimmed(&format!("{old}{new}")), new);
        assert_eq!(trim(new.as_bytes(), CLOCK), None, "nothing more to cut");
    }

    #[test]
    fn errors_and_panics_stay_a_day() {
        let error = "2026-11-05T03:00:00.000000Z ERROR ermine_app: config: bad\n";
        let panic = "2026-11-05T04:00:00.000000Z ERROR ermine_app: panic: panicked at src/x.rs:1:1:\n\
                     boom\n\
                     stack backtrace:\n";
        let bare_panic = "2026-11-05T05:00:00.000000Z  INFO ermine_app: about to fail\n\
                          thread 'main' panicked at src/y.rs:2:2:\n\
                          boom\n";
        let new = "2026-11-05T15:30:00.000000Z  INFO ermine_app: new\n";
        let body = format!(
            "2026-11-04T15:59:59.000000Z ERROR ermine_app: older than a day\n\
             {error}\
             2026-11-05T03:30:00.000000Z  WARN ermine_app: a warning is not an error\n\
             {panic}\
             2026-11-05T04:30:00.000000Z  INFO ermine_app: mentions ERROR later on\n\
             {bare_panic}{new}"
        );
        assert_eq!(trimmed(&body), format!("{error}{panic}{bare_panic}{new}"));
    }

    #[test]
    fn chromium_lines_by_local_time_and_severity() {
        // Local time is UTC+1: 15:30 local is 14:30 UTC, older than the hour.
        let body = "[9:9:1105/153000.000000:WARNING:a.cc(1)] old warning\n\
                    [9:9:1105/040000.000000:ERROR:b.cc(2)] error at night\n\
                    a continuation of the error\n\
                    [9:9:1104/120000.000000:FATAL:c.cc(3)] older than a day\n\
                    [9:9:1105/163000.000000:INFO:d.cc(4)] recent\n";
        assert_eq!(
            trimmed(body),
            "[9:9:1105/040000.000000:ERROR:b.cc(2)] error at night\n\
             a continuation of the error\n\
             [9:9:1105/163000.000000:INFO:d.cc(4)] recent\n"
        );
    }

    #[test]
    fn a_chromium_stamp_from_last_december() {
        let jan = Clock {
            now: 1_798_761_600 + 3600, // 2027-01-01T01:00:00Z
            utc_offset: 0,
        };
        // 2026-12-31T23:30:00, local = UTC.
        assert_eq!(
            stamp_time(b"[1:1:1231/233000.000000:ERROR:x.cc(1)] y", jan),
            Some(1_798_761_600 - 1800)
        );
    }

    #[test]
    fn kept_lines_are_redacted() {
        let body = "[9:9:1105/165000.000000:WARNING:a.cc(1)] Refused 'https://a.example/x?token=SECRET#f'\n\
                    2026-11-05T15:59:00.000000Z  INFO ermine_app: url=https://u:pw@a.example/?q=SECRET\n";
        let out = trimmed(body);
        assert!(!out.contains("SECRET") && !out.contains("pw@"), "{out}");
        assert!(out.contains("https://a.example/x?…"), "{out}");
    }

    #[test]
    fn unstamped_lines_and_a_line_being_written() {
        assert_eq!(trimmed("no stamp at all\n"), "");
        assert_eq!(
            trimmed("2026-11-04T10:00:00.000000Z  INFO yesterday\n2026-11-05T15:3"),
            "2026-11-05T15:3"
        );
        assert_eq!(trim(b"", CLOCK), None);
    }
}
