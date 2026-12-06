// Shell history kept by the daemon from each pane's prompt marks.
//
// Every test runs a scratch plyd whose `HOME` is its own tag dir: the shell
// integration files, the ZDOTDIR shim and `~/.ply/config.toml` all land
// there, so the shells are zsh with ply's hooks and nothing of the user's.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ply_protocol::{
    ClientMsg, Hello, HistoryItem, HistoryKind, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame,
    write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn zsh() -> Option<&'static str> {
    ["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

/// A tag dir and the scratch daemon running in it. Dropping it kills the
/// daemon and removes the dir, so a failed assertion (a panic out of the
/// test) leaves neither behind.
struct Scratch {
    dir: std::path::PathBuf,
    sock: std::path::PathBuf,
    daemon: Option<Child>,
}

impl Scratch {
    /// A fresh tag dir with a `sub` directory and the config the shells
    /// read. No daemon yet.
    fn new(tag: &str, history: bool) -> Self {
        let dir = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        write_config(&dir, history);
        let sock = dir.join("ply/sock");
        Self {
            dir,
            sock,
            daemon: None,
        }
    }

    async fn start(&mut self) {
        self.daemon = Some(spawn_daemon(&self.dir));
        wait_for_socket(&self.sock).await;
    }

    /// SIGKILL: no shutdown save runs.
    fn kill(&mut self) {
        if let Some(mut d) = self.daemon.take() {
            let _ = d.kill();
            let _ = d.wait();
        }
    }

    /// SIGTERM, and wait for the shutdown save and exit.
    fn sigterm(&mut self) {
        let mut d = self.daemon.take().expect("a running daemon");
        unsafe { libc::kill(d.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut exited = false;
        while !exited && Instant::now() < deadline {
            exited = matches!(d.try_wait(), Ok(Some(_)));
            std::thread::sleep(Duration::from_millis(20));
        }
        if !exited {
            let _ = d.kill();
        }
        let _ = d.wait();
        assert!(exited, "plyd ignored SIGTERM");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `config.toml` in ply's folder under the scratch HOME
/// (`~/.klugutils/data/ply`, `KLUG_HOME` removed from plyd's environment).
fn write_config(tmp: &std::path::Path, history: bool) {
    let dir = tmp.join(".klugutils/data/ply");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        format!(
            "[shell]\nprogram = \"{}\"\nlogin = false\nhistory = {history}\n",
            zsh().unwrap()
        ),
    )
    .unwrap();
}

fn spawn_daemon(tmp: &std::path::Path) -> Child {
    Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
        .env("HOME", tmp)
        .env_remove("KLUG_HOME")
        .env_remove("ZDOTDIR")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("PLY_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn plyd")
}

async fn wait_for_socket(sock: &std::path::Path) {
    for _ in 0..200 {
        if sock.exists()
            && let Ok(s) = UnixStream::connect(sock).await
        {
            drop(s);
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("socket never became reachable at {sock:?}");
}

async fn hello(sock: &std::path::Path) -> (OwnedReadHalf, OwnedWriteHalf) {
    let stream = UnixStream::connect(sock).await.expect("connect");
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
    (r, w)
}

async fn attach(sock: &std::path::Path, session: &str) -> (OwnedReadHalf, OwnedWriteHalf, PaneId) {
    let (mut r, mut w) = hello(sock).await;
    write_frame(
        &mut w,
        &ClientMsg::Attach {
            session: session.into(),
            cols: 100,
            rows: 30,
        },
    )
    .await
    .unwrap();
    match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => (r, w, layout.focused),
        other => panic!("expected Attached, got {other:?}"),
    }
}

/// Type `lines` (each ends with Enter) and wait for `marker` in the pane's
/// output. Each marker is printed with `printf 'PLY%s\n' NAME`, so only
/// the command's output has the whole word, never the echoed line.
async fn run(
    r: &mut OwnedReadHalf,
    w: &mut OwnedWriteHalf,
    pane: PaneId,
    lines: &[&str],
    marker: &str,
) {
    let mut bytes = Vec::new();
    for l in lines {
        bytes.extend_from_slice(l.as_bytes());
        bytes.push(b'\r');
    }
    write_frame(w, &ClientMsg::SendInput { pane, bytes })
        .await
        .unwrap();
    let mut seen = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::PaneOutput { bytes, .. })) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
        {
            seen.push_str(&String::from_utf8_lossy(&bytes));
            if seen.contains(marker) {
                return;
            }
        }
    }
    panic!("never saw {marker}; output was {seen:?}");
}

/// A one-shot client: Hello, `QueryHistory`, the reply.
async fn query(sock: &std::path::Path, kind: HistoryKind, q: &str) -> Vec<HistoryItem> {
    let (mut r, mut w) = hello(sock).await;
    write_frame(
        &mut w,
        &ClientMsg::QueryHistory {
            kind,
            query: q.into(),
            limit: 100,
        },
    )
    .await
    .unwrap();
    loop {
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::History { kind: k, items } => {
                assert_eq!(k, kind);
                return items;
            }
            ServerMsg::Error(e) => panic!("query: {e}"),
            _ => {}
        }
    }
}

/// Re-query until `done` holds: the last command's `D` mark lands a moment
/// after its output does.
async fn query_until(
    sock: &std::path::Path,
    kind: HistoryKind,
    done: impl Fn(&[HistoryItem]) -> bool,
) -> Vec<HistoryItem> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let items = query(sock, kind, "").await;
        if done(&items) || Instant::now() > deadline {
            return items;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Plan test 5: three commands — one failing, one typed with a leading
/// space, one in another directory. The query has the two that count,
/// newest first, with their directories, exit statuses and session.
#[tokio::test]
async fn history_records_commands_with_cwd_and_status() {
    if zsh().is_none() {
        return;
    }
    let mut tmp = Scratch::new("hr", true);
    tmp.start().await;
    let sock = tmp.sock.clone();

    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, pane) = attach(&sock, "hr").await;
        run(
            &mut r,
            &mut w,
            pane,
            &["false", " cd sub", "printf 'PLY%s\\n' DONE"],
            "PLYDONE",
        )
        .await;
        let items = query_until(&sock, HistoryKind::Commands, |i| {
            i.iter().any(|i| i.cmd.contains("DONE"))
        })
        .await;
        let brief: Vec<_> = items
            .iter()
            .map(|i| (i.cmd.as_str(), i.exit, i.session.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                ("printf 'PLY%s\\n' DONE", Some(0), "hr"),
                ("false", Some(1), "hr"),
            ],
            "{items:?}"
        );
        assert!(items[0].cwd.ends_with("/sub"), "{items:?}");
        assert!(
            items[1]
                .cwd
                .ends_with(&format!("/p{:x}hr", std::process::id())),
            "{items:?}"
        );
        assert!(items[0].ts >= items[1].ts && items[1].ts > 0);
        // The space-typed command is nowhere, not even as a filter hit.
        assert!(
            query(&sock, HistoryKind::Commands, "cd sub")
                .await
                .is_empty()
        );
        // `QueryHistory`'s filter.
        let only = query(&sock, HistoryKind::Commands, "FALSE").await;
        assert_eq!(only.len(), 1, "{only:?}");
    })
    .await;

    res.expect("timed out");
}

/// Plan test 6: what the 5 s persist tick wrote survives a hard kill (no
/// shutdown save); what SIGTERM's shutdown save wrote survives a restart;
/// and directories rank by use.
#[tokio::test]
async fn history_survives_restarts_and_ranks_dirs() {
    if zsh().is_none() {
        return;
    }
    let mut tmp = Scratch::new("hp", true);
    let sock = tmp.sock.clone();

    // Round 1: one command in the tag dir, three in `sub`. Nothing asks
    // for history, so only the tick can write it; wait out one tick and
    // SIGKILL, which runs no save at all.
    tmp.start().await;
    let r1 = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, pane) = attach(&sock, "hp").await;
        run(
            &mut r,
            &mut w,
            pane,
            &[
                "true",
                " cd sub",
                "printf 'PLY%s\\n' A",
                "printf 'PLY%s\\n' B",
                "printf 'PLY%s\\n' C",
                "printf 'PLY%s\\n' R1",
            ],
            "PLYR1",
        )
        .await;
    })
    .await;
    r1.expect("round 1 timed out");
    // The tick is a timer, so this one wait is on time: a full period
    // after the last command, plus a margin.
    tokio::time::sleep(Duration::from_millis(6500)).await;
    tmp.kill();

    // Round 2: the tick's write is there. Then two more commands and a
    // SIGTERM straight after: the second command's output proves the
    // first one's `D` reached the daemon, and only the shutdown save can
    // have written it.
    tmp.start().await;
    let r2 = timeout(Duration::from_secs(40), async {
        let cmds: Vec<String> = query(&sock, HistoryKind::Commands, "")
            .await
            .into_iter()
            .map(|i| i.cmd)
            .collect();
        assert_eq!(
            cmds,
            [
                "printf 'PLY%s\\n' R1",
                "printf 'PLY%s\\n' C",
                "printf 'PLY%s\\n' B",
                "printf 'PLY%s\\n' A",
                "true"
            ]
        );
        let dirs = query(&sock, HistoryKind::Dirs, "").await;
        assert_eq!(dirs.len(), 2, "{dirs:?}");
        assert!(dirs[0].cwd.ends_with("/sub"), "more-used first: {dirs:?}");
        assert!(
            dirs[1]
                .cwd
                .ends_with(&format!("/p{:x}hp", std::process::id()))
        );

        let (mut r, mut w, pane) = attach(&sock, "hp").await;
        run(
            &mut r,
            &mut w,
            pane,
            &["printf 'PLY%s\\n' R2", "printf 'PLY%s\\n' R3"],
            "PLYR3",
        )
        .await;
    })
    .await;
    r2.expect("round 2 timed out");
    tmp.sigterm();

    // Round 3.
    tmp.start().await;
    let r3 = timeout(Duration::from_secs(20), async {
        let r2 = query(&sock, HistoryKind::Commands, "PLY%s\\n' R2").await;
        assert_eq!(r2.len(), 1, "the shutdown save lost it");
    })
    .await;

    r3.expect("round 3 timed out");
}

/// Plan test 8: `[shell] history = false` records nothing and answers
/// empty — and the commands run while it was off don't turn up once it is
/// back on.
#[tokio::test]
async fn history_off_records_nothing() {
    if zsh().is_none() {
        return;
    }
    let mut tmp = Scratch::new("ho", false);
    tmp.start().await;
    let sock = tmp.sock.clone();

    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, pane) = attach(&sock, "ho").await;
        run(
            &mut r,
            &mut w,
            pane,
            // The last one, typed with a space, is never history either
            // way; its output says the others' `D` marks have landed.
            &[
                "printf 'PLY%s\\n' OFF",
                "printf 'PLY%s\\n' OFF2",
                " printf 'PLY%s\\n' SYNC",
            ],
            "PLYSYNC",
        )
        .await;
        assert!(query(&sock, HistoryKind::Commands, "").await.is_empty());
        assert!(query(&sock, HistoryKind::Dirs, "").await.is_empty());

        // On again (read per flush, no restart): only what runs now.
        write_config(&tmp.dir, true);
        run(&mut r, &mut w, pane, &["printf 'PLY%s\\n' ON"], "PLYON").await;
        let items = query_until(&sock, HistoryKind::Commands, |i| !i.is_empty()).await;
        let cmds: Vec<&str> = items.iter().map(|i| i.cmd.as_str()).collect();
        assert_eq!(cmds, ["printf 'PLY%s\\n' ON"]);
    })
    .await;

    res.expect("timed out");
}
