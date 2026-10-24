//! End to end: a real `hoarder daemon` in a scratch `HOARDER_HOME`, driven
//! by the `hoarder` CLI over its socket. macOS only (the daemon opens a
//! hidden window, so it needs a GUI session); run with
//! `cargo test -- --ignored`.
//!
//! The daemon runs with `HOARDER_ISOLATED=1`: no clipboard watcher, no
//! system clipboard writes, no global hotkeys. It therefore never touches
//! the user's clipboard, their running Hoarder, `~/.hoarder` or the
//! LaunchAgent (`HOARDER_HOME` keeps the data, lock, socket and log in
//! the temp dir, and the LaunchAgent code is skipped when it is set).

#![cfg(target_os = "macos")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_hoarder");

struct Daemon {
    child: Child,
}

impl Daemon {
    fn start(home: &Path) -> Daemon {
        let child = Command::new(BIN)
            .arg("daemon")
            .env("HOARDER_HOME", home)
            .env("HOARDER_ISOLATED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn daemon");
        let d = Daemon { child };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let out = hoarder(home, &["status"], None);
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

fn hoarder(home: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .env("HOARDER_HOME", home)
        .env("HOARDER_ISOLATED", "1")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hoarder");
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    child.wait_with_output().expect("wait hoarder")
}

/// One raw JSON request line over the socket; the response line.
fn raw_request(home: &Path, line: &str) -> String {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(home.join("hoarder.sock")).expect("connect");
    s.write_all(format!("{line}\n").as_bytes()).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut out = String::new();
    BufReader::new(&s).read_line(&mut out).unwrap();
    out.trim_end().to_string()
}

/// Run and require success; returns stdout.
fn ok(home: &Path, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    let out = hoarder(home, args, stdin);
    assert!(
        out.status.success(),
        "hoarder {args:?} failed ({}): {}",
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

/// Decrypt `items.json` with the scratch `.key`, as `crypto::decrypt` does.
fn decrypt_items(home: &Path) -> serde_json::Value {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    let hex = std::fs::read_to_string(home.join(".key")).unwrap();
    let key: Vec<u8> = (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex.trim()[i..i + 2], 16).unwrap())
        .collect();
    let blob = std::fs::read(home.join("items.json")).unwrap();
    assert_eq!(&blob[..6], b"HRDR1\0", "items.json is not encrypted");
    let cipher = XChaCha20Poly1305::new_from_slice(&key).unwrap();
    let plain = cipher
        .decrypt(XNonce::from_slice(&blob[6..30]), &blob[30..])
        .expect("items.json decrypts");
    serde_json::from_slice(&plain).unwrap()
}

fn scratch_home() -> PathBuf {
    // Short: the socket path must fit in sun_path (104 bytes on macOS).
    let d = std::env::temp_dir().join(format!("hrd-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

#[test]
#[ignore = "starts a real daemon; needs a macOS GUI session"]
fn copy_paste_list_survive_a_kill_9() {
    let home = scratch_home();
    let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    assert!(
        !home.starts_with(real_home.join(".hoarder")),
        "scratch dir must not be the real data dir"
    );

    let daemon = Daemon::start(&home);
    assert!(home.join("hoarder.sock").exists(), "socket in HOARDER_HOME");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.join("hoarder.sock"))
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
        .env("HOARDER_HOME", &home)
        .env("HOARDER_ISOLATED", "1")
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
        hoarder(&home, &["paste", "--bogus"], None).status.code(),
        Some(2)
    );
    assert_eq!(
        hoarder(&home, &["paste", "-n", "99"], None).status.code(),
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
        status.contains("agent: not installed, not loaded (Hoarder.scratch-"),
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
        let log = std::fs::read_to_string(home.join("hoarder.log")).unwrap_or_default();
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
    let gone = hoarder(&home, &["status"], None);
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
