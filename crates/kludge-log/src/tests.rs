//! The format and the trim, on an injected clock (never the wall clock,
//! never a sleep), over temp files.

use super::*;

/// 2026-11-05T15:00:00Z.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_793_890_800)
}

fn at(secs_before: u64) -> SystemTime {
    now() - Duration::from_secs(secs_before)
}

fn scratch(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("kludge-log-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn text(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap()
}

#[test]
fn stamps_are_utc_and_sortable() {
    assert_eq!(stamp(UNIX_EPOCH), "1970-01-01T00:00:00.000000Z");
    assert_eq!(stamp(now()), "2026-11-05T15:00:00.000000Z");
    assert_eq!(
        stamp(UNIX_EPOCH + Duration::from_micros(1_709_251_199_000_042)),
        "2024-02-29T23:59:59.000042Z"
    );
    assert_eq!(
        stamp(UNIX_EPOCH + Duration::from_secs(951_868_800)),
        "2000-03-01T00:00:00.000000Z"
    );
    assert!(stamp(at(1)) < stamp(now()));
    assert_eq!(
        line(now(), Level::Info, "hello"),
        "2026-11-05T15:00:00.000000Z  INFO hello\n"
    );
    assert_eq!(
        line(now(), Level::Error, "panic: x\nmore\n"),
        "2026-11-05T15:00:00.000000Z ERROR panic: x\nmore\n"
    );
}

#[test]
fn the_stamp_and_level_are_read_back() {
    let l = line(now(), Level::Warn, "w");
    assert_eq!(stamp_of(l.as_bytes()), Some(&b"2026-11-05T15:00:00"[..]));
    assert_eq!(
        stamp_of(b"[2026-11-05T15:00:00.000Z] >>        {}"),
        Some(&b"2026-11-05T15:00:00"[..])
    );
    assert_eq!(
        stamp_of(b"\x1b[2m2026-11-05T15:00:00Z\x1b[0m INFO x"),
        Some(&b"2026-11-05T15:00:00"[..])
    );
    for bad in [
        &b"   0: frame"[..],
        b"",
        b"2026-11-05 15:00:00 x",
        b"[15:00:00.123] >> x",
        b"2026-1x-05T15:00:00",
    ] {
        assert_eq!(stamp_of(bad), None, "{:?}", String::from_utf8_lossy(bad));
    }
    assert_eq!(
        strip_stamp("2026-11-05T15:00:00.000000Z ERROR Error: x"),
        "Error: x"
    );
    assert_eq!(
        strip_stamp("2026-11-05T15:00:00.000000Z  INFO kludge server: up"),
        "kludge server: up"
    );
    assert_eq!(strip_stamp("   0: the message"), "   0: the message");
    assert_eq!(level_of("Error: the store is closed"), Level::Error);
    assert_eq!(
        level_of("thread 'x' panicked at src/a.rs:1:1:"),
        Level::Error
    );
    assert_eq!(level_of("warning: a thing"), Level::Warn);
    assert_eq!(
        level_of("kludge server: an ERROR was mentioned"),
        Level::Info
    );
    assert_eq!(
        strip_ansi("\x1b[31mred\x1b[0m \x1b]0;title\x07plain"),
        "red plain"
    );
}

#[test]
fn records_older_than_an_hour_go_with_their_continuation_lines() {
    let old = format!(
        "{}{}",
        line(at(3601), Level::Info, "old"),
        "a continuation of the old record\n"
    );
    let edge = line(at(3600), Level::Info, "exactly an hour");
    let new = format!(
        "{}  indented continuation\n\n{}",
        line(at(60), Level::Warn, "new"),
        line(now(), Level::Info, "newest")
    );
    let body = format!("{old}{edge}{new}");
    assert_eq!(text(trim(body.as_bytes(), now())), format!("{edge}{new}"));
    // Nothing more to cut.
    let once = trim(body.as_bytes(), now());
    assert_eq!(trim(&once, now()), once);
}

#[test]
fn errors_and_panics_stay_a_day_and_a_mention_of_error_does_not() {
    let error = line(at(5 * 3600), Level::Error, "Error: the server failed");
    let panic = format!(
        "{}thread 'kludge-session-3' panicked at src/app.rs:10:5:\nboom\nnote: run with `RUST_BACKTRACE=1`\n",
        line(at(6 * 3600), Level::Error, "panic: boom at src/app.rs:10:5")
    );
    let bare_panic = format!(
        "{}thread 'main' panicked at src/y.rs:2:2:\nboom\n",
        line(at(7 * 3600), Level::Info, "about to fail")
    );
    let mention = line(
        at(2 * 3600),
        Level::Info,
        "kludge server: ERROR in the name of a file",
    );
    let warn = line(at(3 * 3600), Level::Warn, "a warning is not an error");
    let dap_error = "[2026-11-05T10:00:00.000Z] !! error   evaluate x: NameError\n";
    let dap_note = "[2026-11-05T10:00:00.000Z] !! note    launched\n";
    let too_old = line(at(24 * 3600 + 1), Level::Error, "older than a day");
    let new = line(at(10), Level::Info, "new");
    let body =
        format!("{too_old}{error}{panic}{bare_panic}{mention}{warn}{dap_error}{dap_note}{new}");
    assert_eq!(
        text(trim(body.as_bytes(), now())),
        format!("{error}{panic}{bare_panic}{dap_error}{new}")
    );
}

#[test]
fn empty_garbled_and_partial_logs() {
    assert!(trim(b"", now()).is_empty());
    // No stamp anywhere: nothing to date, so nothing is kept.
    assert!(trim(b"garbage\n\x00\xff\xfe\nmore garbage\n", now()).is_empty());
    // Unstamped lines before the first record go; the record stays.
    let new = line(at(5), Level::Info, "new");
    assert_eq!(
        text(trim(
            format!("orphan\n   orphan frame\n{new}").as_bytes(),
            now()
        )),
        new
    );
    // A line still being written stays, whatever its age.
    let old = line(at(2 * 3600), Level::Info, "old");
    assert_eq!(
        text(trim(format!("{old}2026-11-05T14:5").as_bytes(), now())),
        "2026-11-05T14:5"
    );
    // A clock before the epoch keeps everything stamped.
    let early = UNIX_EPOCH + Duration::from_secs(10);
    assert_eq!(trim(old.as_bytes(), early), old.as_bytes());
}

#[test]
fn an_open_append_handle_keeps_appending_after_a_trim() {
    let d = scratch("inplace");
    let p = d.join("server.log");
    append(&p, &line(at(2 * 3600), Level::Info, "old")).unwrap();
    let mut writer = OpenOptions::new().append(true).open(&p).unwrap();
    writer
        .write_all(line(at(30), Level::Info, "kept").as_bytes())
        .unwrap();
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&p).unwrap().ino()
    };
    let dropped = trim_file(&p, now()).unwrap();
    assert_eq!(dropped, line(at(2 * 3600), Level::Info, "old").len());
    // The writer's next line lands right after what was kept: no gap, no
    // hole of zeros, the same file.
    write_locked(&writer, line(now(), Level::Info, "after").as_bytes()).unwrap();
    writer.flush().unwrap();
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        format!(
            "{}{}",
            line(at(30), Level::Info, "kept"),
            line(now(), Level::Info, "after")
        )
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let m = std::fs::metadata(&p).unwrap();
        assert_eq!(m.ino(), inode, "the same inode");
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
    let names: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["server.log".to_string()], "no stray file");
    assert_eq!(trim_file(&p, now()).unwrap(), 0);
    assert_eq!(trim_file(&d.join("missing.log"), now()).unwrap(), 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn rotated_logs_are_removed() {
    let d = scratch("rotated");
    for n in [
        "draft.log.1",
        "dap.log.old",
        "draft.log",
        "server.log",
        "x.log.2",
    ] {
        std::fs::write(d.join(n), "x").unwrap();
    }
    let mut gone: Vec<String> = remove_rotated(&d)
        .into_iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    gone.sort();
    assert_eq!(gone, vec!["dap.log.old", "draft.log.1"]);
    assert!(d.join("draft.log").exists() && d.join("x.log.2").exists());
    let _ = std::fs::remove_dir_all(&d);
}
