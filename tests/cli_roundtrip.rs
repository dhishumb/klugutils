//! End to end: a real `pluck daemon` in a scratch `PLUCK_HOME`, driven
//! by the `pluck` CLI over its socket. macOS only (the daemon opens a
//! hidden window, so it needs a GUI session); run with
//! `cargo test -- --ignored`.
//!
//! The daemon runs with `PLUCK_ISOLATED=1`: no clipboard watcher, no
//! system clipboard writes, no global hotkeys. It therefore never touches
//! the user's clipboard, their running daemon, `~/.pluck` or the
//! LaunchAgent (`PLUCK_HOME` keeps the data, lock, socket and log in
//! the temp dir, and the LaunchAgent code is skipped when it is set).

#![cfg(target_os = "macos")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_pluck");

/// The store key every scratch daemon and client here uses
/// (`PLUCK_TEST_KEY`, honoured by debug builds with `PLUCK_HOME` set), so
/// these tests never touch the Keychain.
const TEST_KEY_HEX: &str = "abababababababababababababababababababababababababababababababab";

/// The scratch environment every daemon and client here runs in: the
/// data dir, the test key, a scratch recovery key file (never
/// `~/.config/dhishumb`), and Ply's runtime and state dirs under `home`
/// (no stray plyd under the user's).
fn scratch_env<'a>(c: &'a mut Command, home: &Path) -> &'a mut Command {
    c.env("PLUCK_HOME", home)
        .env("PLUCK_ISOLATED", "1")
        .env("PLUCK_TEST_KEY", TEST_KEY_HEX)
        .env("DHISHUMB_RECOVERY_PUB", home.join("recovery.pub"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("PLY_STATE_DIR", home.join("ply"))
}

struct Daemon {
    child: Child,
}

impl Daemon {
    fn start(home: &Path) -> Daemon {
        let child = scratch_env(Command::new(BIN).arg("daemon"), home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn daemon");
        let d = Daemon { child };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let out = pluck(home, &["status"], None);
            if out.status.success() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "daemon did not answer within 20 s: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        d
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// SIGKILL, no chance to clean up (`Child::kill` sends SIGKILL).
    fn kill_9(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pluck(home: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = scratch_env(Command::new(BIN).args(args), home)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pluck");
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    child.wait_with_output().expect("wait pluck")
}

/// One raw JSON request line over the socket; the response line.
fn raw_request(home: &Path, line: &str) -> String {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(home.join("pluck.sock")).expect("connect");
    s.write_all(format!("{line}\n").as_bytes()).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut out = String::new();
    BufReader::new(&s).read_line(&mut out).unwrap();
    out.trim_end().to_string()
}

/// Run and require success; returns stdout.
fn ok(home: &Path, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    let out = pluck(home, args, stdin);
    assert!(
        out.status.success(),
        "pluck {args:?} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn ok_text(home: &Path, args: &[&str]) -> String {
    String::from_utf8(ok(home, args, None)).unwrap()
}

fn tiny_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(3, 2);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgba([x as u8 * 80, y as u8 * 120, 200, 255]);
    }
    let mut png = Vec::new();
    // A non-default encoding (best compression), so a re-encode by the
    // daemon would show up as a byte difference.
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Paeth,
    );
    img.write_with_encoder(enc).unwrap();
    png
}

/// Decrypt `items.json` with the test key, as `crypto::decrypt` does.
fn decrypt_items(home: &Path) -> serde_json::Value {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    let key = scratch_key(home);
    let blob = std::fs::read(home.join("items.json")).unwrap();
    assert_eq!(&blob[..6], b"HRDR1\0", "items.json is not encrypted");
    let cipher = XChaCha20Poly1305::new_from_slice(&key).unwrap();
    let plain = cipher
        .decrypt(XNonce::from_slice(&blob[6..30]), &blob[30..])
        .expect("items.json decrypts");
    serde_json::from_slice(&plain).unwrap()
}

/// Send one raw request line and keep the connection open: a `Menu` is
/// answered only when the panel picks or cancels.
fn raw_send(home: &Path, line: &str) -> std::os::unix::net::UnixStream {
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(home.join("pluck.sock")).expect("connect");
    s.write_all(format!("{line}\n").as_bytes()).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    s
}

/// The response line on a connection from `raw_send`, waiting at most 5 s.
fn read_answer(s: std::os::unix::net::UnixStream) -> String {
    use std::io::{BufRead, BufReader};
    // EINVAL on macOS when the daemon has already answered and closed.
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut out = String::new();
    BufReader::new(&s)
        .read_line(&mut out)
        .expect("an answer within 5 s");
    out.trim_end().to_string()
}

/// The daemon's log once it has `needle` `times` times (or after `within`).
fn wait_log(home: &Path, needle: &str, times: usize, within: Duration) -> String {
    let deadline = Instant::now() + within;
    loop {
        let log = std::fs::read_to_string(home.join("pluck.log")).unwrap_or_default();
        if log.matches(needle).count() >= times || Instant::now() > deadline {
            return log;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn scratch_home(tag: &str) -> PathBuf {
    // Short: the socket path must fit in sun_path (104 bytes on macOS).
    let d = std::env::temp_dir().join(format!("hrd-it-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

#[test]
#[ignore = "starts a real daemon; needs a macOS GUI session"]
fn copy_paste_list_survive_a_kill_9() {
    let home = scratch_home("c");
    let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    assert!(
        !home.starts_with(real_home.join(".pluck")),
        "scratch dir must not be the real data dir"
    );

    let daemon = Daemon::start(&home);
    assert!(home.join("pluck.sock").exists(), "socket in PLUCK_HOME");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.join("pluck.sock"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "socket is owner-only");
    }

    // Text through stdin, the pbcopy way.
    ok(&home, &["copy"], Some(b"hi\n"));
    assert_eq!(ok_text(&home, &["paste"]), "hi");
    let ls = ok_text(&home, &["ls"]);
    assert_eq!(ls.lines().count(), 1, "ls: {ls}");
    assert!(ls.lines().next().unwrap().contains('¶'), "ls: {ls}");
    assert!(ls.contains("hi"), "ls: {ls}");

    // An image from a file, back out byte-identical.
    let png = tiny_png();
    let fixture = home.join("fixture.png");
    std::fs::write(&fixture, &png).unwrap();
    ok(&home, &["copy", "--image", fixture.to_str().unwrap()], None);
    assert_eq!(ok(&home, &["paste", "--image"], None), png);
    // Stored encrypted, not as the plain PNG.
    let blobs: Vec<_> = std::fs::read_dir(home.join("blobs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(blobs.len(), 1, "{blobs:?}");
    assert_ne!(std::fs::read(&blobs[0]).unwrap(), png);

    // Files: stored as absolute paths, pasted one per line. Relative
    // arguments are made absolute against the client's cwd.
    let (a, b) = (home.join("a"), home.join("b"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let out = Command::new(BIN)
        .args(["copy", "a", b.to_str().unwrap()])
        .current_dir(&home)
        .env("PLUCK_HOME", &home)
        .env("PLUCK_ISOLATED", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        ok_text(&home, &["paste"]),
        format!("{}\n{}\n", a.display(), b.display())
    );

    // A usage error exits 2; a missing item exits 1.
    assert_eq!(
        pluck(&home, &["paste", "--bogus"], None).status.code(),
        Some(2)
    );
    assert_eq!(
        pluck(&home, &["paste", "-n", "99"], None).status.code(),
        Some(1)
    );

    // kill -9, restart: everything is still there and items.json decrypts.
    daemon.kill_9();
    let daemon = Daemon::start(&home);
    let ls = ok_text(&home, &["ls"]);
    let lines: Vec<&str> = ls.lines().collect();
    assert_eq!(lines.len(), 3, "ls after restart: {ls}");
    assert!(lines[0].contains('▤'), "{ls}");
    assert!(lines[1].contains('▣'), "{ls}");
    assert!(lines[2].contains('¶'), "{ls}");
    let items = decrypt_items(&home);
    assert_eq!(items.as_array().map(Vec::len), Some(3), "{items}");
    assert_eq!(ok(&home, &["paste", "-n", "1"], None), png);

    let status = ok_text(&home, &["status"]);
    assert!(status.starts_with("running\n"), "{status}");
    assert!(
        status.contains(&format!("pid {}\n", daemon.pid())),
        "{status}"
    );
    assert!(status.contains("items 3 (0 pinned)"), "{status}");
    // A scratch home has its own LaunchAgent label, never installed here;
    // the log has two daemon starts (before and after the kill -9).
    assert!(
        status.contains("agent: not installed, not loaded (com.dhishumb.pluck.scratch-"),
        "{status}"
    );
    assert!(status.contains("restarts since "), "{status}");
    assert!(status.contains(": 2 (last "), "{status}");

    // Settings writes config.json and sends Reload; the daemon re-reads
    // every field and logs which ones changed.
    let cfg_path = home.join("config.json");
    let cfg = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg.contains("\"panel_rows\": 8"), "{cfg}");
    std::fs::write(
        &cfg_path,
        cfg.replace("\"panel_rows\": 8", "\"panel_rows\": 5"),
    )
    .unwrap();
    assert_eq!(raw_request(&home, "\"Reload\""), "\"Ok\"");
    // The log is written by a pump thread; give it a moment.
    let deadline = Instant::now() + Duration::from_secs(3);
    let log = loop {
        let log = std::fs::read_to_string(home.join("pluck.log")).unwrap_or_default();
        if log.contains("config reloaded (panel_rows)") || Instant::now() > deadline {
            break log;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(log.contains("config reloaded (panel_rows)"), "{log}");

    // pin / rm / clear keep their promises.
    assert_eq!(ok_text(&home, &["pin", "2"]), "pinned 2\n");
    ok(&home, &["clear"], None);
    let ls = ok_text(&home, &["ls"]);
    assert_eq!(ls.lines().count(), 1, "clear keeps pinned items: {ls}");
    assert!(ls.contains("[pinned] hi"), "{ls}");
    assert!(
        std::fs::read_dir(home.join("blobs"))
            .unwrap()
            .next()
            .is_none(),
        "the cleared image's blob is gone"
    );
    ok(&home, &["rm", "0"], None);
    assert_eq!(ok_text(&home, &["ls"]), "");

    drop(daemon);
    let gone = pluck(&home, &["status"], None);
    assert_eq!(gone.status.code(), Some(1));
    let gone_out = String::from_utf8_lossy(&gone.stdout);
    assert!(gone_out.starts_with("not running\nagent: "), "{gone_out}");
    assert!(
        String::from_utf8_lossy(&gone.stderr).contains("daemon not running"),
        "{}",
        String::from_utf8_lossy(&gone.stderr)
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
#[ignore = "starts a real daemon; needs a macOS GUI session"]
fn menu_requests_show_wait_and_cancel() {
    let home = scratch_home("m");
    let daemon = Daemon::start(&home);
    // The socket answers before the event loop is up; the panel can be
    // shown once its window has been configured on the first frame.
    let log = wait_log(&home, "window subrole", 1, Duration::from_secs(10));
    assert!(log.contains("window subrole"), "{log}");
    ok(&home, &["copy"], Some(b"one"));
    ok(&home, &["copy"], Some(b"two"));

    // A raw Menu opens the panel on its lines and waits for a pick.
    let started = Instant::now();
    let first = raw_send(
        &home,
        r#"{"Menu":{"lines":["zebra-menu-line","yak-menu-line"],"prompt":null}}"#,
    );
    let log = wait_log(
        &home,
        "panel shown (menu, 2 rows)",
        1,
        Duration::from_secs(2),
    );
    assert!(log.contains("panel shown (menu, 2 rows)"), "{log}");
    assert!(started.elapsed() < Duration::from_secs(2));

    // A second Menu cancels the first.
    let second = raw_send(&home, r#"{"Menu":{"lines":["x"],"prompt":"Pick"}}"#);
    assert_eq!(read_answer(first), "\"Cancelled\"");
    let log = wait_log(
        &home,
        "panel shown (menu, 1 rows)",
        1,
        Duration::from_secs(2),
    );
    assert!(log.contains("panel shown (menu, 1 rows)"), "{log}");

    // `pluck show` still opens the clipboard, sized for its items as
    // before, and that cancels the menu on screen.
    ok(&home, &["show"], None);
    let log = wait_log(
        &home,
        "panel shown (clipboard, 2 rows)",
        1,
        Duration::from_secs(2),
    );
    assert!(log.contains("panel shown (clipboard, 2 rows)"), "{log}");
    assert_eq!(read_answer(second), "\"Cancelled\"");

    // The CLI: piped stdin waits; a cancel exits 1 with nothing printed.
    let child = Command::new(BIN)
        .args(["menu", "--prompt", "Pick a host"])
        .env("PLUCK_HOME", &home)
        .env("PLUCK_ISOLATED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = child;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"alpha\nbeta\n")
        .unwrap();
    let log = wait_log(
        &home,
        "panel shown (menu, 2 rows)",
        2,
        Duration::from_secs(3),
    );
    assert_eq!(
        log.matches("panel shown (menu, 2 rows)").count(),
        2,
        "{log}"
    );
    ok(&home, &["show"], None);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    // Nothing to pick from is an error, exit 2.
    assert_eq!(pluck(&home, &["menu"], Some(b"")).status.code(), Some(2));

    // The lines never reach the log; the outcome does.
    let log = std::fs::read_to_string(home.join("pluck.log")).unwrap();
    for line in ["zebra-menu-line", "yak-menu-line", "alpha", "beta"] {
        assert!(!log.contains(line), "{line} logged: {log}");
    }
    assert!(log.contains("ipc menu (2 lines): cancelled"), "{log}");

    drop(daemon);
    let _ = std::fs::remove_dir_all(&home);
}

/// The test key as bytes (no key file: 3.17.0 keeps none).
fn scratch_key(home: &Path) -> Vec<u8> {
    assert!(!home.join(".key").exists(), "no key file on disk");
    let hex = TEST_KEY_HEX;
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex.trim()[i..i + 2], 16).unwrap())
        .collect()
}

/// `HRDR1\0 | nonce | ciphertext`, as `crypto::encrypt` writes.
fn encrypt_for(home: &Path, plain: &[u8]) -> Vec<u8> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    let cipher = XChaCha20Poly1305::new_from_slice(&scratch_key(home)).unwrap();
    let nonce = [5u8; 24];
    let mut out = b"HRDR1\0".to_vec();
    out.extend_from_slice(&nonce);
    out.extend(cipher.encrypt(XNonce::from_slice(&nonce), plain).unwrap());
    out
}

fn decrypt_notes(home: &Path) -> serde_json::Value {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    let blob = std::fs::read(home.join("notes.json")).unwrap();
    assert_eq!(&blob[..6], b"HRDR1\0", "notes.json is not encrypted");
    let cipher = XChaCha20Poly1305::new_from_slice(&scratch_key(home)).unwrap();
    let plain = cipher
        .decrypt(XNonce::from_slice(&blob[6..30]), &blob[30..])
        .expect("notes.json decrypts");
    serde_json::from_slice(&plain).unwrap()
}

#[test]
#[ignore = "starts a real daemon; needs a macOS GUI session"]
fn note_opens_the_editor_and_history_operations_leave_notes_alone() {
    let home = scratch_home("n");
    // The test key is known, so the notes file can be written before start.
    let notes = br#"[{"id":3,"label":"walrus-note-label","text":"walrus body\nline two","created":1,"updated":2}]"#;
    std::fs::write(home.join("notes.json"), encrypt_for(&home, notes)).unwrap();

    let daemon = Daemon::start(&home);
    let log = wait_log(&home, "window subrole", 1, Duration::from_secs(10));
    assert!(log.contains("notes: 1 loaded"), "{log}");

    // `pluck note` opens the editor on the full panel within 2 s.
    let started = Instant::now();
    ok(&home, &["note"], None);
    let log = wait_log(&home, "panel shown (note, ", 1, Duration::from_secs(2));
    assert!(log.contains("panel shown (note, 8 rows)"), "{log}");
    assert!(started.elapsed() < Duration::from_secs(2));
    // Leaving a blank new note creates nothing.
    ok(&home, &["show"], None);
    wait_log(&home, "panel shown (clipboard", 1, Duration::from_secs(2));

    // History operations leave notes.json alone.
    let before = std::fs::read(home.join("notes.json")).unwrap();
    ok(&home, &["copy"], Some(b"one"));
    ok(&home, &["copy"], Some(b"two"));
    ok(&home, &["clear"], None);
    assert_eq!(ok_text(&home, &["ls"]), "");
    assert_eq!(
        std::fs::read(home.join("notes.json")).unwrap(),
        before,
        "pluck clear touched notes.json"
    );

    // And they survive a kill -9 and restart.
    daemon.kill_9();
    let daemon = Daemon::start(&home);
    let log = wait_log(&home, "notes: 1 loaded", 2, Duration::from_secs(10));
    assert_eq!(log.matches("notes: 1 loaded").count(), 2, "{log}");
    let back = decrypt_notes(&home);
    assert_eq!(back[0]["label"], "walrus-note-label");
    assert_eq!(back[0]["text"], "walrus body\nline two");
    assert!(!log.contains("walrus"), "note contents logged: {log}");

    drop(daemon);
    let _ = std::fs::remove_dir_all(&home);
}

/// 3.17.4: a recovery key made while the daemon runs is sealed to at once,
/// by the daemon, with the key it holds (`Request::Seal`); a rotation the
/// same. Scratch only: `PLUCK_HOME`, the test key (no Keychain), the
/// recovery file under it.
#[test]
#[ignore = "starts a real daemon; needs a macOS GUI session"]
fn a_recovery_key_made_while_the_daemon_runs_is_sealed_to_at_once() {
    let home = scratch_home("seal");
    let d = Daemon::start(&home);
    let check = |h: &Path| -> serde_json::Value {
        serde_json::from_slice(&ok(h, &["store", "seal", "--check", "--json"], None)).unwrap()
    };
    assert_eq!(check(&home)["recovery"], "none", "no recovery key yet");
    assert!(!home.join("db-key.age").exists());
    // `pluck recovery create`: the daemon seals now, not at its next start.
    let out = ok_text(&home, &["recovery", "create"]);
    assert!(
        out.contains("Pluck: sealed to the current key"),
        "the output (holding a scratch secret, not printed) lacks the line"
    );
    assert!(out.contains("kludge db seal, issei store seal, ply store seal, ermine store seal"));
    let st = check(&home);
    assert_eq!(st["recovery"], "sealed", "{st}");
    let r1 = st["recipient"].as_str().unwrap().to_string();
    assert_eq!(st["sealed_to"], r1.as_str());
    // The daemon is the same one: nothing restarted.
    assert_eq!(
        wait_log(&home, "recovery: key sealed to", 1, Duration::from_secs(2))
            .matches("recovery: key sealed to")
            .count(),
        1
    );
    // Asked again: already sealed.
    let again = raw_request(&home, r#""Seal""#);
    assert!(
        again.contains("already sealed to the current key"),
        "{again}"
    );
    // Rotated: sealed to the new one at once.
    let out = ok_text(&home, &["recovery", "rotate"]);
    assert!(
        out.contains("Pluck: sealed to the current key"),
        "the output (holding a scratch secret, not printed) lacks the line"
    );
    let st = check(&home);
    assert_eq!(st["recovery"], "sealed");
    assert_ne!(st["recipient"].as_str().unwrap(), r1);
    // The log names the recipient (public) and never the secret.
    let log = std::fs::read_to_string(home.join("pluck.log")).unwrap_or_default();
    assert!(!log.contains("AGE-SECRET-KEY-1"), "a secret in the log");
    drop(d);
    // No daemon: create says so and names the fix.
    std::fs::remove_file(home.join("recovery.pub")).unwrap();
    let out = ok_text(&home, &["recovery", "create"]);
    assert!(
        out.contains("Pluck is not running, so its key is not sealed to the new key yet: run `pluck store seal`"),
        "the output (holding a scratch secret, not printed) lacks the line"
    );
    let _ = std::fs::remove_dir_all(&home);
}
