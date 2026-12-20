// A window that stops reading — a laptop asleep behind a remote bridge, a
// link that stalled — cannot grow plyd's memory: what is queued for it is
// bounded in bytes, and past the bound it is resynced from the screens
// instead of being sent everything it missed. Before, a stuck window held
// its session's whole broadcast: 1,024 events of up to 256 KiB each.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

struct Daemon {
    child: Child,
    dir: std::path::PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // This test's own daemon, by its handle: never another plyd.
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Daemon {
    async fn start(tag: &str) -> Self {
        let dir = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = std::fs::File::create(dir.join("plyd.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_plyd"))
            .env("XDG_RUNTIME_DIR", &dir)
            .env("PLY_STATE_DIR", &dir)
            .env("PLY_CONFIG", dir.join("config.toml"))
            .env("PLY_NO_RC", "1")
            .env("SHELL", "/bin/sh")
            .env_remove("HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("PLYD_EXEC_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("spawn plyd");
        let d = Daemon { child, dir };
        for _ in 0..200 {
            if UnixStream::connect(d.sock()).await.is_ok() {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("plyd never came up; log:\n{}", d.log());
    }

    fn sock(&self) -> std::path::PathBuf {
        self.dir.join("ply/sock")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("plyd.log")).unwrap_or_default()
    }

    /// Resident memory, in bytes.
    fn rss(&self) -> usize {
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &self.child.id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<usize>()
            .expect("ps rss")
            * 1024
    }
}

async fn attach(sock: &std::path::Path, name: &str) -> (OwnedReadHalf, OwnedWriteHalf, PaneId) {
    let stream = UnixStream::connect(sock).await.unwrap();
    let (mut r, mut w) = stream.into_split();
    write_frame(
        &mut w,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await
    .unwrap();
    let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
    write_frame(
        &mut w,
        &ClientMsg::Attach {
            session: name.into(),
            cols: 80,
            rows: 24,
        },
    )
    .await
    .unwrap();
    loop {
        if let ServerMsg::Attached { layout, .. } =
            read_frame::<_, ServerMsg>(&mut r).await.unwrap()
        {
            return (r, w, layout.focused);
        }
    }
}

/// Read until `pane` shows `needle` (output or a re-render): what came,
/// as (output bytes, re-renders, layouts).
async fn read_until(r: &mut OwnedReadHalf, pane: PaneId, needle: &str) -> (usize, usize, usize) {
    let (mut output, mut replays, mut layouts) = (0, 0, 0);
    // The tail of what was seen, enough to hold the needle across frames.
    let mut tail: Vec<u8> = Vec::new();
    loop {
        let bytes = match read_frame::<_, ServerMsg>(r).await.unwrap() {
            ServerMsg::PaneOutput { pane: p, bytes } if p == pane => {
                output += bytes.len();
                bytes
            }
            ServerMsg::PaneReplay { pane: p, bytes } if p == pane => {
                replays += 1;
                bytes
            }
            ServerMsg::Layout(_) => {
                layouts += 1;
                continue;
            }
            _ => continue,
        };
        tail.extend_from_slice(&bytes);
        if tail.windows(needle.len()).any(|w| w == needle.as_bytes()) {
            return (output, replays, layouts);
        }
        let keep = tail.len().saturating_sub(needle.len());
        tail.drain(..keep);
    }
}

/// What the pane prints while one window is stuck: eight times the
/// window's 4 MiB bound.
const FLOOD: usize = 32_000_000;

/// `bytes` of 70-column lines, then a marker the typed line can't hold.
fn flood(bytes: usize, marker: &str) -> Vec<u8> {
    format!(
        "yes 0123456789012345678901234567890123456789012345678901234567890123456789 | head -c {bytes}; printf 'PLY%s\\n' {marker}\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn a_window_that_stops_reading_cannot_grow_plyd() {
    let d = Daemon::start("sc").await;
    let run = async {
        // Two windows on one session: `fast` reads everything, `slow`
        // will stop reading.
        let (mut fast_r, mut fast_w, pane) = attach(&d.sock(), "flood").await;
        let (mut slow_r, _slow_w, slow_pane) = attach(&d.sock(), "flood").await;
        assert_eq!(pane, slow_pane);

        // Once with both reading: the pane's scrollback fills to its
        // 10,000 rows and plyd's allocator has seen a flood, so what is
        // measured next is what a stuck window adds.
        write_frame(
            &mut fast_w,
            &ClientMsg::SendInput {
                pane,
                bytes: flood(2_000_000, "WARM"),
            },
        )
        .await
        .unwrap();
        let (warm_fast, warm_slow) = tokio::join!(
            read_until(&mut fast_r, pane, "PLYWARM"),
            read_until(&mut slow_r, pane, "PLYWARM")
        );
        assert!(warm_fast.0 > 1_900_000 && warm_slow.0 > 1_900_000);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let before = d.rss();

        // Now `slow` reads nothing while the pane prints 32 MB more.
        write_frame(
            &mut fast_w,
            &ClientMsg::SendInput {
                pane,
                bytes: flood(FLOOD, "FLOOD"),
            },
        )
        .await
        .unwrap();
        // plyd's memory every 50 ms while it prints, and once at the end.
        let most = std::cell::Cell::new(before);
        let sample = async {
            loop {
                most.set(most.get().max(d.rss()));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            got = read_until(&mut fast_r, pane, "PLYFLOOD") => {
                assert!(got.0 >= FLOOD, "the fast window missed output: {got:?}");
            }
            () = sample => {}
        }
        let peak = most.get().max(d.rss());
        let grew = peak.saturating_sub(before);

        // `slow` reads again: a resync — a fresh layout and the pane's
        // screen — and the marker, never the 32 MB it missed.
        let (output, replays, layouts) = timeout(
            Duration::from_secs(30),
            read_until(&mut slow_r, pane, "PLYFLOOD"),
        )
        .await
        .expect("the slow window never caught up");
        eprintln!(
            "plyd rss {} MiB before, peak +{} MiB with a stuck window; the slow window got {} MiB of output, {replays} re-render(s), {layouts} layout(s)",
            before >> 20,
            grew >> 20,
            output >> 20
        );
        (grew, output, replays, layouts)
    };
    let (grew, output, replays, layouts) = timeout(Duration::from_secs(120), run)
        .await
        .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
    assert!(layouts >= 1 && replays >= 1, "never resynced");
    assert!(
        output < 12_000_000,
        "the stuck window was sent {output} bytes of what it missed"
    );
    // The bound is 4 MiB; the rest is slack for the allocator and the
    // sockets. Without it the stuck window held all 32 MB printed.
    assert!(
        grew < 16 << 20,
        "plyd grew {} MiB with one stuck window; log:\n{}",
        grew >> 20,
        d.log()
    );
}
